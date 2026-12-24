# Pester 3.4. Offline: llama.cpp is replaced by fixtures/FakeLlama.cs, compiled here. No model is run.
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$bench = Join-Path $here '..\bench.ps1'

function New-FakeLlama {
    $dir = Join-Path $TestDrive ("llama-{0}" -f [guid]::NewGuid())
    New-Item -ItemType Directory -Path $dir | Out-Null
    $src = Get-Content -Raw (Join-Path $here 'fixtures\FakeLlama.cs')
    foreach ($exe in 'llama-server.exe', 'llama-bench.exe') {
        Add-Type -TypeDefinition $src -OutputAssembly (Join-Path $dir $exe) -OutputType ConsoleApplication
    }
    $dir
}

function New-Model {
    $model = Join-Path $TestDrive 'model.gguf'
    Set-Content -Path $model -Value 'x'
    $model
}

# Bind to port 0, read the port the OS gave, release it.
function Get-FreePort {
    $l = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback, 0)
    $l.Start()
    $port = $l.LocalEndpoint.Port
    $l.Stop()
    $port
}

function Test-PidAlive([string]$PidFile) {
    if (-not (Test-Path $PidFile)) { return $false }
    $id = [int](Get-Content $PidFile)
    [bool](Get-Process -Id $id -ErrorAction SilentlyContinue)
}

function Stop-Pid([string]$PidFile) {
    if (Test-Path $PidFile) { Stop-Process -Id ([int](Get-Content $PidFile)) -Force -ErrorAction SilentlyContinue }
}

Describe 'bench.ps1' {
    It 'throws before starting anything when the model file is missing' {
        { & $bench -Model (Join-Path $TestDrive 'missing.gguf') -Out (Join-Path $TestDrive 'out') } | Should Throw 'model not found'
        Test-Path (Join-Path $TestDrive 'out') | Should Be $false
    }

    It 'throws when llama.cpp is not where fetch-models.ps1 unpacks it' {
        { & $bench -Model (New-Model) -LlamaDir (Join-Path $TestDrive 'nollama') -Out (Join-Path $TestDrive 'out') } | Should Throw 'llama-server.exe not found'
    }

    It 'looks for llama.cpp under $env:WHISPER_MODELS when it is set' {
        $model = New-Model
        $models = Join-Path $TestDrive 'env-models'
        $saved = $env:WHISPER_MODELS
        try {
            $env:WHISPER_MODELS = $models
            { & $bench -Model $model -Out (Join-Path $TestDrive 'out') } | Should Throw "not found under $models\llama-cpp-vulkan"
        } finally { $env:WHISPER_MODELS = $saved }
    }

    It 'looks for llama.cpp under %USERPROFILE%\Whisper-models when WHISPER_MODELS is not set' {
        $model = New-Model
        $home2 = Join-Path $TestDrive 'home'
        $saved = $env:WHISPER_MODELS, $env:USERPROFILE
        try {
            $env:WHISPER_MODELS = $null
            $env:USERPROFILE = $home2
            { & $bench -Model $model -Out (Join-Path $TestDrive 'out') } | Should Throw "not found under $home2\Whisper-models\llama-cpp-vulkan"
        } finally { $env:WHISPER_MODELS, $env:USERPROFILE = $saved }
    }

    It 'fails fast when the server port is already in use' {
        $llama = New-FakeLlama
        $pidFile = Join-Path $TestDrive 'port.pid'
        # An ephemeral port held open by the test, so a real bench on 8089 elsewhere cannot clash.
        $listener = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback, 0)
        $listener.Start()
        $busy = $listener.LocalEndpoint.Port
        $savedPid = $env:FAKE_LLAMA_PIDFILE
        try {
            $env:FAKE_LLAMA_PIDFILE = $pidFile
            { & $bench -Model (New-Model) -LlamaDir $llama -Port $busy -Out (Join-Path $TestDrive 'out-port') } | Should Throw "port $busy is already in use"
            Test-Path $pidFile | Should Be $false
        } finally {
            $listener.Stop()
            $env:FAKE_LLAMA_PIDFILE = $savedPid
            Stop-Pid $pidFile
        }
    }

    It 'stops a server that never gets healthy' {
        $llama = New-FakeLlama
        $pidFile = Join-Path $TestDrive 'hang.pid'
        $saved = $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE
        try {
            $env:FAKE_LLAMA_MODE = 'hang'
            $env:FAKE_LLAMA_PIDFILE = $pidFile
            { & $bench -Model (New-Model) -LlamaDir $llama -Port (Get-FreePort) -Out (Join-Path $TestDrive 'out-hang') -HealthTimeoutSec 3 } | Should Throw 'not healthy'
            Test-Path $pidFile | Should Be $true
            Test-PidAlive $pidFile | Should Be $false
        } finally {
            $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE = $saved
            Stop-Pid $pidFile
        }
    }

    It 'throws a clear error and stops the server when the chat template hides the dictation' {
        $llama = New-FakeLlama
        $pidFile = Join-Path $TestDrive 'http.pid'
        $saved = $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE
        try {
            $env:FAKE_LLAMA_MODE = 'http'
            $env:FAKE_LLAMA_PIDFILE = $pidFile
            { & $bench -Model (New-Model) -LlamaDir $llama -Port (Get-FreePort) -Out (Join-Path $TestDrive 'out-http') } | Should Throw 'dictation text not found in the formatted prompt'
            Test-Path $pidFile | Should Be $true
            Test-PidAlive $pidFile | Should Be $false
        } finally {
            $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE = $saved
            Stop-Pid $pidFile
        }
    }

    It 'keeps going when llama-bench writes to stderr, saves that stderr, and writes bench.json' {
        $llama = New-FakeLlama
        $out = Join-Path $TestDrive 'out-stderr'
        $pidFile = Join-Path $TestDrive 'stderr.pid'
        $saved = $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE
        try {
            $env:FAKE_LLAMA_MODE = 'http'
            $env:FAKE_LLAMA_PIDFILE = $pidFile
            # Getting as far as the server's template step proves the stderr line did not stop the run.
            { & $bench -Model (New-Model) -LlamaDir $llama -Port (Get-FreePort) -Out $out } | Should Throw 'dictation text not found in the formatted prompt'
            (Get-Content -Raw (Join-Path $out 'llama-bench.stderr.log')) -match 'Found 1 Vulkan devices' | Should Be $true
            Test-Path (Join-Path $out 'bench.json') | Should Be $true
        } finally {
            $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE = $saved
            Stop-Pid $pidFile
        }
    }

    It 'reports llama-server''s exit code when it exits during start-up' {
        $llama = New-FakeLlama
        $pidFile = Join-Path $TestDrive 'exit3.pid'
        $saved = $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE
        try {
            $env:FAKE_LLAMA_MODE = 'exit3'
            $env:FAKE_LLAMA_PIDFILE = $pidFile
            { & $bench -Model (New-Model) -LlamaDir $llama -Port (Get-FreePort) -Out (Join-Path $TestDrive 'out-exit3') } | Should Throw 'exited with 3'
        } finally {
            $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE = $saved
            Stop-Pid $pidFile
        }
    }

    # t5-vf-17, t5-vf-50: a bad value stops at the parameter, not minutes into a run.
    It 'refuses a bench timeout that is not a positive number of seconds' {
        $llama = New-FakeLlama
        foreach ($bad in 0, -5) {
            { & $bench -Model (New-Model) -LlamaDir $llama -Out (Join-Path $TestDrive "out-badtimeout$bad") -LlamaBenchTimeoutSec $bad } | Should Throw 'LlamaBenchTimeoutSec'
        }
    }

    It 'refuses a KV cache type llama.cpp does not know' {
        $llama = New-FakeLlama
        { & $bench -Model (New-Model) -LlamaDir $llama -Out (Join-Path $TestDrive 'out-badcache') -CacheType 'q9_9' } | Should Throw 'CacheType'
    }

    It 'names the ruling''s context steps in its comment' {
        $text = Get-Content -Raw $bench
        $text -match '8192, 6144, 4096' | Should Be $true
        $text -match '8192, 4096, 2048' | Should Be $false
    }

    It 'kills a hung llama-bench after -LlamaBenchTimeoutSec, records it, and goes on to the server' {
        $llama = New-FakeLlama
        $out = Join-Path $TestDrive 'out-benchhang'
        $benchPid = Join-Path $TestDrive 'benchhang.pid'
        $pidFile = Join-Path $TestDrive 'benchhang-server.pid'
        $saved = $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE, $env:FAKE_LLAMA_BENCH_MODE, $env:FAKE_LLAMA_BENCH_PIDFILE
        try {
            $env:FAKE_LLAMA_MODE = 'http'
            $env:FAKE_LLAMA_PIDFILE = $pidFile
            $env:FAKE_LLAMA_BENCH_MODE = 'hang'
            $env:FAKE_LLAMA_BENCH_PIDFILE = $benchPid
            { & $bench -Model (New-Model) -LlamaDir $llama -Port (Get-FreePort) -Out $out -LlamaBenchTimeoutSec 6 } | Should Throw 'dictation text not found in the formatted prompt'
            Test-Path $benchPid | Should Be $true
            Test-PidAlive $benchPid | Should Be $false
            (Get-Content -Raw (Join-Path $out 'bench.json') | ConvertFrom-Json).llama_bench.error -match 'timed out after 6 s' | Should Be $true
        } finally {
            $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE, $env:FAKE_LLAMA_BENCH_MODE, $env:FAKE_LLAMA_BENCH_PIDFILE = $saved
            Stop-Pid $benchPid
            Stop-Pid $pidFile
        }
    }

    It 'passes -CtxSize and -Ngl to llama-server and -Ngl to llama-bench' {
        $llama = New-FakeLlama
        $out = Join-Path $TestDrive 'out-ctx'
        $pidFile = Join-Path $TestDrive 'ctx.pid'
        $saved = $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE
        try {
            $env:FAKE_LLAMA_MODE = 'http'
            $env:FAKE_LLAMA_PIDFILE = $pidFile
            { & $bench -Model (New-Model) -LlamaDir $llama -Port (Get-FreePort) -Out $out -CtxSize 4096 -Ngl 30 } | Should Throw 'dictation text not found in the formatted prompt'
            $json = Get-Content -Raw (Join-Path $out 'bench.json') | ConvertFrom-Json
            $json.server_args -match '--ctx-size 4096 ' | Should Be $true
            $json.server_args -match '-ngl 30 ' | Should Be $true
            $json.llama_bench_args -match '-ngl 30 ' | Should Be $true
        } finally {
            $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE = $saved
            Stop-Pid $pidFile
        }
    }

    It 'passes -CacheType as the K and V cache type to llama-server and llama-bench' {
        $llama = New-FakeLlama
        $out = Join-Path $TestDrive 'out-kv'
        $pidFile = Join-Path $TestDrive 'kv.pid'
        $saved = $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE
        try {
            $env:FAKE_LLAMA_MODE = 'http'
            $env:FAKE_LLAMA_PIDFILE = $pidFile
            { & $bench -Model (New-Model) -LlamaDir $llama -Port (Get-FreePort) -Out $out -CacheType q8_0 } | Should Throw 'dictation text not found in the formatted prompt'
            $json = Get-Content -Raw (Join-Path $out 'bench.json') | ConvertFrom-Json
            $json.server_args -match '-ctk q8_0 -ctv q8_0' | Should Be $true
            $json.llama_bench_args -match '-ctk q8_0 -ctv q8_0' | Should Be $true
        } finally {
            $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE = $saved
            Stop-Pid $pidFile
        }
    }

    It 'starts llama-server with --fit off, so it never quietly changes the measured setup' {
        $llama = New-FakeLlama
        $out = Join-Path $TestDrive 'out-fit'
        $pidFile = Join-Path $TestDrive 'fit.pid'
        $saved = $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE
        try {
            $env:FAKE_LLAMA_MODE = 'http'
            $env:FAKE_LLAMA_PIDFILE = $pidFile
            { & $bench -Model (New-Model) -LlamaDir $llama -Port (Get-FreePort) -Out $out } | Should Throw 'dictation text not found in the formatted prompt'
            (Get-Content -Raw (Join-Path $out 'bench.json') | ConvertFrom-Json).server_args -match '--fit off' | Should Be $true
        } finally {
            $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE = $saved
            Stop-Pid $pidFile
        }
    }

    It 'warns and marks a measurement invalid when the stream never sends a stop chunk' {
        $llama = New-FakeLlama
        $out = Join-Path $TestDrive 'out-echo'
        $pidFile = Join-Path $TestDrive 'echo.pid'
        $saved = $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE
        try {
            $env:FAKE_LLAMA_MODE = 'echo'
            $env:FAKE_LLAMA_PIDFILE = $pidFile
            $warnings = @(& $bench -Model (New-Model) -LlamaDir $llama -Port (Get-FreePort) -Out $out 3>&1 | Where-Object { $_ -is [Management.Automation.WarningRecord] })
            ($warnings | Where-Object { "$_" -match 'no stop chunk' }).Count -gt 0 | Should Be $true
            $json = Get-Content -Raw (Join-Path $out 'bench.json') | ConvertFrom-Json
            $json.short.runs[0].valid | Should Be $false
            $null -eq $json.short.runs[0].ttft_ms | Should Be $true
            $null -eq $json.short.median_total_ms | Should Be $true
            $null -eq $json.prefix_reuse.prefix_reused | Should Be $true
            $null -eq $json.load_to_first_token_s | Should Be $true
        } finally {
            $env:FAKE_LLAMA_MODE, $env:FAKE_LLAMA_PIDFILE = $saved
            Stop-Pid $pidFile
        }
    }
}
