<#
.SYNOPSIS
Measures the text model on this PC with llama.cpp (Vulkan build) and writes bench.json and bench.md.

.DESCRIPTION
1. llama-bench -m <Model> -ngl <Ngl, default 99> -fa 1 -ctk/-ctv <CacheType, default f16> -p 512 -n 128.
2. llama-server (-ngl <Ngl>, --ctx-size <CtxSize, default 8192>, -ctk/-ctv <CacheType>, --fit off, one slot, -md <Draft> with the MTP draft type when given),
   then streamed /completion runs:
   (a) short dictation, 60 tokens out: time to first token and total (3 runs, prompt not reused);
   (b) paragraph, 150 tokens out: the same;
   (c) prefix reuse: the (b) prompt with cache_prompt off, then the fixed prefix fed (n_predict 0,
       cache_prompt, id_slot 0) and the same (b) prompt again on that slot. Repeated with --swa-full;
   (d) sustained: (b) repeated for 10 minutes, tok/s per minute.
   Also: load time, the GPU memory lines Vulkan prints in the server log, and process memory.
The server always stops in a finally block. Holding locks/model is the caller's job (P0-SPIKE).

.EXAMPLE
powershell -NoProfile -File app/ai/scripts/bench.ps1 -Model $env:USERPROFILE\Whisper-models\gemma-4-E4B-it-UD-Q4_K_XL.gguf -Draft $env:USERPROFILE\Whisper-models\mtp-gemma-4-E4B-it.gguf
Models folder: $env:WHISPER_MODELS if set, else %USERPROFILE%\Whisper-models. Output: %USERPROFILE%\Whisper-bench\<time>.
#>
param(
    [Parameter(Mandatory = $true)][string]$Model,
    [string]$Draft,
    # Never %LOCALAPPDATA%: Claude sessions on this PC write AppData into a private copy other processes cannot see.
    [string]$Out = (Join-Path $env:USERPROFILE ('Whisper-bench\' + (Get-Date -Format 'yyyyMMdd-HHmmss'))),
    [string]$LlamaDir = (Join-Path $(if ($env:WHISPER_MODELS) { $env:WHISPER_MODELS } else { Join-Path $env:USERPROFILE 'Whisper-models' }) 'llama-cpp-vulkan'),
    # 14 GB can take longer than 10 minutes to load from a slow disk.
    [int]$HealthTimeoutSec = 600,
    # llama-bench -p 512 -n 128 takes minutes, not half an hour; past this it is hung.
    [ValidateRange(1, 86400)][int]$LlamaBenchTimeoutSec = 1800,
    [int]$Port = 8089,
    # P0-SPIKE steps these down (ctx 8192, 6144, 4096; then partial offload) when the model does not fit.
    [int]$CtxSize = 8192,
    [int]$Ngl = 99,
    # KV cache type for K and V (f16 is llama.cpp's default; q8_0 halves the cache, -fa on allows it for V).
    [ValidateSet('f32', 'f16', 'bf16', 'q8_0', 'q5_1', 'q5_0', 'q4_1', 'q4_0', 'iq4_nl')][string]$CacheType = 'f16'
)
$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $Model -PathType Leaf)) { throw "model not found: $Model" }
if ($Draft -and -not (Test-Path -LiteralPath $Draft -PathType Leaf)) { throw "draft not found: $Draft" }
$serverExe = Get-ChildItem -LiteralPath $LlamaDir -Recurse -Filter 'llama-server.exe' -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $serverExe) { throw "llama-server.exe not found under $LlamaDir (run fetch-models.ps1)" }
$benchExe = Join-Path $serverExe.DirectoryName 'llama-bench.exe'
if (-not (Test-Path -LiteralPath $benchExe)) { throw "llama-bench.exe not found next to $($serverExe.FullName)" }

$Base = "http://127.0.0.1:$Port"
$SustainMinutes = 10

# An old llama-server on the port would answer instead of ours and skew every number.
function Assert-PortFree {
    $c = New-Object Net.Sockets.TcpClient
    try { $c.Connect('127.0.0.1', $Port); $inUse = $true } catch { $inUse = $false } finally { $c.Close() }
    if ($inUse) { throw "port $Port is already in use (an old llama-server? check Get-Process llama-server)" }
}
Assert-PortFree

New-Item -ItemType Directory -Path $Out -Force | Out-Null

# Prompt laid out as t3 fixes it: system, mode rules, mode comments, the "hey whisper" context, then the dictation.
# Bench text only; the product's prompts come later, with the user's go.
$System = 'You clean up dictated text. Keep the meaning and the speaker''s words. Fix punctuation, casing and filler words. Output only the cleaned text.'
$ModeRules = "Mode: Slack message. Rules: short sentences; no greeting unless dictated; British spelling; numbers as digits; keep names exactly as spoken."
$ModeComments = "Past comments from the user on drafts in this mode:`n- Do not add exclamation marks.`n- Keep my lists as lists.`n- Never sign off with my name."
$Context = 'Context given with hey whisper: the reply is to Sam, about moving the design review.'
$Short = 'um so yeah can we move the design review to thursday afternoon instead because the build wont be ready by wednesday and i would rather show something that actually works you know'
$Para = 'okay so here is where we are with the release um the scaffold is in and it builds on the test machine but the installer still fails when it tries to sign the binary because there is no signing tool on that box so i think we either install one or we turn signing off for the internal builds which is probably fine since only we use them and then the other thing is the model download it is about fifteen gigabytes so it takes a while on a home line but it resumes if it drops so that should be okay and after that we can run the benchmark and see if the speed targets hold which is really the main question for this week so let me know if thursday works for you'

function Format-Prompt([string]$Dictation) {
    $body = @{
        messages = @(
            @{ role = 'system'; content = "$System`n`n$ModeRules`n`n$ModeComments" },
            @{ role = 'user'; content = "$Context`n`nDictation: $Dictation" }
        )
        chat_template_kwargs = @{ enable_thinking = $false }
    } | ConvertTo-Json -Depth 5 -Compress
    (Invoke-RestMethod -Method Post -Uri "$Base/apply-template" -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($body))).prompt
}

function Invoke-Stream([hashtable]$Body) {
    $Body.stream = $true
    $bytes = [Text.Encoding]::UTF8.GetBytes(($Body | ConvertTo-Json -Depth 5 -Compress))
    $req = [Net.HttpWebRequest]::Create("$Base/completion")
    $req.Method = 'POST'; $req.ContentType = 'application/json'; $req.Proxy = $null
    $req.Timeout = 600000; $req.ReadWriteTimeout = 600000; $req.ContentLength = $bytes.Length
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $s = $req.GetRequestStream(); $s.Write($bytes, 0, $bytes.Length); $s.Close()
    $resp = $req.GetResponse()
    $reader = New-Object IO.StreamReader($resp.GetResponseStream(), [Text.Encoding]::UTF8)
    $ttft = $null; $final = $null
    try {
        while ($null -ne ($line = $reader.ReadLine())) {
            if (-not $line.StartsWith('data: ')) { continue }
            $d = $line.Substring(6) | ConvertFrom-Json
            if ($null -eq $ttft -and $d.content) { $ttft = $sw.Elapsed.TotalMilliseconds }
            if ($d.stop) { $final = $d; break }
        }
    } finally { $reader.Close(); $resp.Close() }
    if ($null -eq $final) {
        # No timings arrive without the stop chunk: record nothing rather than 0 ms.
        Write-Warning "bench: /completion stream ended with no stop chunk; this measurement is invalid"
        return [ordered]@{ valid = $false; ttft_ms = $null; total_ms = $null; prompt_n = $null; prompt_ms = $null; predicted_n = $null; predicted_ms = $null; tok_s = $null; draft_n = $null; draft_n_accepted = $null }
    }
    $t = $final.timings
    [ordered]@{
        valid = $true
        ttft_ms = $(if ($null -ne $ttft) { [math]::Round($ttft, 1) } else { $null }); total_ms = [math]::Round($sw.Elapsed.TotalMilliseconds, 1)
        prompt_n = $t.prompt_n; prompt_ms = $t.prompt_ms; predicted_n = $t.predicted_n
        predicted_ms = $t.predicted_ms; tok_s = $t.predicted_per_second
        draft_n = $t.draft_n; draft_n_accepted = $t.draft_n_accepted
    }
}

function Measure-Job([string]$Prompt, [int]$NOut, [int]$Runs) {
    $all = @(1..$Runs | ForEach-Object { Invoke-Stream @{ prompt = $Prompt; n_predict = $NOut; ignore_eos = $true; cache_prompt = $false; id_slot = 0 } })
    $ok = @($all | Where-Object { $_.valid })
    $ttft = @($ok | ForEach-Object { $_.ttft_ms } | Where-Object { $null -ne $_ } | Sort-Object)
    $total = @($ok | ForEach-Object { $_.total_ms } | Sort-Object)
    [ordered]@{
        n_out = $NOut; valid_runs = $ok.Count
        median_ttft_ms = $(if ($ttft.Count) { $ttft[[int][math]::Floor($ttft.Count / 2)] } else { $null })
        median_total_ms = $(if ($total.Count) { $total[[int][math]::Floor($total.Count / 2)] } else { $null })
        runs = $all
    }
}

function Measure-PrefixReuse([string]$Full, [string]$Prefix) {
    # The same (b) prompt both times; only the prefix warm-up differs.
    $without = Invoke-Stream @{ prompt = $Full; n_predict = 150; ignore_eos = $true; cache_prompt = $false; id_slot = 0 }
    # The warm-up cuts the slot's cache back to the prefix, so the timed run can reuse the prefix and no more.
    $warm = Invoke-RestMethod -Method Post -Uri "$Base/completion" -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes((@{ prompt = $Prefix; n_predict = 0; cache_prompt = $true; id_slot = 0 } | ConvertTo-Json -Compress)))
    $with = Invoke-Stream @{ prompt = $Full; n_predict = 150; ignore_eos = $true; cache_prompt = $true; id_slot = 0 }
    [ordered]@{
        # Prefix-only reuse shows as with.prompt_n close to without.prompt_n - prefix_tokens; near 0 means the whole prompt was reused.
        without = $without; with = $with; prefix_tokens = $warm.tokens_evaluated
        prefix_reused = $(if ($with.valid -and $without.valid) { $with.prompt_n -lt 0.5 * $without.prompt_n } else { $null })
    }
}

function Join-Args([string[]]$Argv) {
    ($Argv | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join ' '
}

function Start-Llama([string]$Tag, [string[]]$Extra) {
    $log = Join-Path $Out "server-$Tag.log"
    # --fit is on by default (b12774) and may move layers or experts to fit; off, the run measures exactly these settings or fails.
    $argv = @('-m', $Model, '-ngl', "$Ngl", '-fa', 'on', '--ctx-size', "$CtxSize", '-ctk', $CacheType, '-ctv', $CacheType, '--fit', 'off', '-np', '1', '--host', '127.0.0.1', '--port', "$Port")
    if ($Draft) { $argv += @('-md', $Draft, '--spec-type', 'draft-mtp', '--spec-draft-n-max', '4') }
    $argv += $Extra
    $argLine = Join-Args $argv
    Assert-PortFree
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $serverExe.FullName -ArgumentList $argLine -RedirectStandardError $log -RedirectStandardOutput "$log.out" -NoNewWindow -PassThru
    $null = $p.Handle # keeps ExitCode readable after the process ends (PS 5.1)
    # The caller only gets the process once it is healthy, so any failure before that must stop it here.
    $healthy = $false
    try {
        while ($true) {
            if ($p.HasExited) { throw "llama-server ($Tag) exited with $($p.ExitCode): $((Get-Content -LiteralPath $log -Tail 15) -join ' | ')" }
            if ($sw.Elapsed.TotalSeconds -gt $HealthTimeoutSec) { throw "llama-server ($Tag) not healthy after $HealthTimeoutSec s" }
            try {
                if ((Invoke-WebRequest -Uri "$Base/health" -UseBasicParsing -TimeoutSec 5).StatusCode -eq 200) { break }
            } catch { }
            Start-Sleep -Milliseconds 500
        }
        $healthy = $true
    } finally {
        if (-not $healthy -and -not $p.HasExited) {
            Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
            $p.WaitForExit(15000) | Out-Null
        }
    }
    @{ proc = $p; log = $log; load_s = [math]::Round($sw.Elapsed.TotalSeconds, 2); args = $argLine }
}

function Stop-Llama($Server) {
    if ($Server -and -not $Server.proc.HasExited) {
        Stop-Process -Id $Server.proc.Id -Force -ErrorAction SilentlyContinue
        $Server.proc.WaitForExit(15000) | Out-Null
    }
}

function Get-Memory($Server) {
    $p = $Server.proc
    $p.Refresh()
    $lines = @(Get-Content -LiteralPath $Server.log, "$($Server.log).out" -ErrorAction SilentlyContinue)
    $vk = @($lines | Where-Object { $_ -match 'Vulkan|ggml_vulkan|buffer size|MiB free' })
    $bufMiB = 0.0
    foreach ($l in $vk) { if ($l -match 'Vulkan\d+\S*\s+.*buffer size\s*=\s*([\d.]+)\s*MiB') { $bufMiB += [double]$Matches[1] } }
    [ordered]@{
        vulkan_buffers_mib = $bufMiB
        vulkan_log = @($vk | Select-Object -First 80)
        working_set_bytes = $p.WorkingSet64; peak_working_set_bytes = $p.PeakWorkingSet64; private_bytes = $p.PrivateMemorySize64
    }
}

$result = [ordered]@{
    when = (Get-Date).ToString('o'); model = $Model; draft = $Draft
    llama_server = $serverExe.FullName; computer = $env:COMPUTERNAME
}

$server = $null
try {
    # 1. llama-bench as its own process: on PS 5.1 a native stderr line under 'Stop' would end this script.
    #    A failure is recorded and the server runs still happen.
    $benchErr = Join-Path $Out 'llama-bench.stderr.log'
    $benchOut = Join-Path $Out 'llama-bench.stdout.json'
    $result.llama_bench_args = Join-Args @('-m', $Model, '-ngl', "$Ngl", '-fa', '1', '-ctk', $CacheType, '-ctv', $CacheType, '-p', '512', '-n', '128', '-o', 'json')
    $bp = Start-Process -FilePath $benchExe -ArgumentList $result.llama_bench_args -RedirectStandardOutput $benchOut -RedirectStandardError $benchErr -NoNewWindow -PassThru
    $null = $bp.Handle # keeps ExitCode readable after the process ends
    if (-not $bp.WaitForExit($LlamaBenchTimeoutSec * 1000)) {
        # A GPU or driver hang must not block the whole bench.
        Stop-Process -Id $bp.Id -Force -ErrorAction SilentlyContinue
        $bp.WaitForExit(15000) | Out-Null
        $result.llama_bench = @{ error = "timed out after $LlamaBenchTimeoutSec s and was killed, see $benchErr" }
    } else {
        $benchRaw = Get-Content -Raw -LiteralPath $benchOut
        $result.llama_bench = if ($bp.ExitCode -eq 0) { try { $benchRaw | ConvertFrom-Json } catch { @{ raw = $benchRaw } } } else { @{ error = "exit $($bp.ExitCode), see $benchErr" } }
    }

    # 2. llama-server runs.
    $server = Start-Llama 'default' @()
    $result.load_s = $server.load_s
    $result.server_args = $server.args
    $promptShort = Format-Prompt $Short
    $promptPara = Format-Prompt $Para
    # Cut before "Dictation: ", after the context's line break, so the prefix does not end mid-word or on a space.
    $at = $promptPara.IndexOf("Dictation: $Para")
    if ($at -lt 0) { throw "dictation text not found in the formatted prompt (the chat template changed it), so the prefix for (c) cannot be cut: $promptPara" }
    $prefix = $promptPara.Substring(0, $at)

    $result.short = Measure-Job $promptShort 60 3
    $result.paragraph = Measure-Job $promptPara 150 3
    $first = $result.short.runs[0]
    $result.load_to_first_token_s = $(if ($first.valid -and $null -ne $first.ttft_ms) { [math]::Round($server.load_s + $first.ttft_ms / 1000, 2) } else { $null })
    $result.prefix_reuse = Measure-PrefixReuse $promptPara $prefix
    $result.memory = Get-Memory $server

    $per = @()
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalMinutes -lt $SustainMinutes) {
        $r = Invoke-Stream @{ prompt = $promptPara; n_predict = 150; ignore_eos = $true; cache_prompt = $true; id_slot = 0 }
        if (-not $r.valid) { Write-Warning 'bench: sustained run stopped early on an invalid measurement'; break }
        $per += [pscustomobject]@{ minute = [int][math]::Floor($sw.Elapsed.TotalMinutes); tok_s = $r.tok_s }
    }
    $result.sustained = @($per | Group-Object minute | ForEach-Object {
            [ordered]@{ minute = [int]$_.Name + 1; runs = $_.Count; avg_tok_s = [math]::Round(($_.Group | Measure-Object tok_s -Average).Average, 2) }
        })
    $result.memory_after_sustained = Get-Memory $server
    Stop-Llama $server

    $server = Start-Llama 'swa-full' @('--swa-full')
    $result.swa_full = [ordered]@{ load_s = $server.load_s; prefix_reuse = (Measure-PrefixReuse $promptPara $prefix); memory = (Get-Memory $server) }
} catch {
    $result.error = "$_"
    throw
} finally {
    Stop-Llama $server
    $result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $Out 'bench.json') -Encoding UTF8

    $md = @("# Bench $($result.when)", '', "- Model: ``$Model``", "- Draft: ``$Draft``", "- Server: ``$($result.server_args)``", '')
    if ($result.error) { $md += "**Error:** $($result.error)", '' }
    $md += '| Measure | Value |', '|---|---|'
    $md += "| Load (s) | $($result.load_s) |"
    $md += "| Load to first token (s) | $($result.load_to_first_token_s) |"
    if ($result.short) { $md += "| (a) short, 60 out: median TTFT / total (ms) | $($result.short.median_ttft_ms) / $($result.short.median_total_ms) |" }
    if ($result.paragraph) { $md += "| (b) paragraph, 150 out: median TTFT / total (ms) | $($result.paragraph.median_ttft_ms) / $($result.paragraph.median_total_ms) |" }
    if ($result.prefix_reuse) { $pr = $result.prefix_reuse; $md += "| (c) prompt ms without / with prefix reuse | $($pr.without.prompt_ms) ($($pr.without.prompt_n) tok) / $($pr.with.prompt_ms) ($($pr.with.prompt_n) tok), reused: $($pr.prefix_reused) |" }
    if ($result.swa_full) { $pr = $result.swa_full.prefix_reuse; $md += "| (c) same with --swa-full | $($pr.without.prompt_ms) ($($pr.without.prompt_n) tok) / $($pr.with.prompt_ms) ($($pr.with.prompt_n) tok), reused: $($pr.prefix_reused) |" }
    foreach ($s in @($result.sustained)) { if ($s) { $md += "| (d) minute $($s.minute) tok/s | $($s.avg_tok_s) ($($s.runs) runs) |" } }
    if ($result.memory) { $md += "| Vulkan buffers (MiB) | $($result.memory.vulkan_buffers_mib) |", "| Process private bytes | $($result.memory.private_bytes) |" }
    if ($result.swa_full) { $md += "| Vulkan buffers with --swa-full (MiB) | $($result.swa_full.memory.vulkan_buffers_mib) |" }
    $md += '', 'Raw numbers, Vulkan log lines and llama-bench output: `bench.json`.'
    $md | Set-Content -LiteralPath (Join-Path $Out 'bench.md') -Encoding UTF8
    Write-Host "bench: wrote $Out\bench.json and bench.md"
}
