<#
.SYNOPSIS
Writes the D1-SPEECH test clips (16 kHz mono 16-bit WAV) with Windows' built-in speech synthesis.
No download. Output: app/ai/tests/fixtures/speech/*.wav (overwritten).
.EXAMPLE
powershell -NoProfile -File app/ai/scripts/make-speech-fixtures.ps1
.EXAMPLE
powershell -NoProfile -File app/ai/scripts/make-speech-fixtures.ps1 -Only speed-short,speed-paragraph,speed-email
#>
param(
    [string]$Out = (Join-Path $PSScriptRoot '..\tests\fixtures\speech'),
    # Only these clips (the rest are left as they are).
    [string[]]$Only = @()
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech

# Each clip: name, then parts; a number is a pause in milliseconds, text is spoken.
$clips = [ordered]@{
    'plain'          = @(600, 'send the report by Friday', 600)
    'wake'           = @(600, 'hey whisper I need an email for the landlord', 600)
    'mid-wake'       = @(600, 'send the report by Friday', 900, 'hey whisper I am writing to my boss', 600)
    'no-wake'        = @(600, 'I told him hey whisper was the app', 600)
    'mixed-01'       = @(600, 'please book a table for four at seven tonight', 600)
    'mixed-02'       = @(600, 'the whisper of the wind was quiet that night', 600)
    'mixed-03'       = @(600, 'hey there can you send me the slides', 600)
    'mixed-04'       = @(600, 'we never ship on a Friday afternoon', 600)
    'mixed-05'       = @(600, 'remind me to call Priya about the budget', 600)
    'mixed-06'       = @(600, 'she said hey and then whispered the answer', 600)
    'mixed-07'       = @(600, 'the meeting moved to Tuesday at three', 600)
    'mixed-08'       = @(600, 'I do not think the numbers add up', 600)
    'mixed-09'       = @(600, 'whisper it to me later please', 600)
    'mixed-10'       = @(600, 'hey whiskey is not a drink I like', 600)
    # Gate S (decision 42, `whisper-eval --speed`): a basic short sentence the light edit has work
    # in (filler, so not the fast path), a paragraph of about 130 words spoken over about 45 s, and
    # an email for a styled mode. The clean short case uses 'plain'.
    'speed-short'    = @(600, 'um so can you send me the notes from the meeting today', 600)
    'speed-paragraph' = @(600, 'so the plan for the launch is mostly settled but there are a few things I want to go over before Friday', 700,
        'first the landing page needs the new screenshots and the pricing table has to match what finance signed off last week', 700,
        'second we still have not decided who answers support questions over the weekend so I think we should rotate it between the three of us', 700,
        'third the press note is drafted but legal wants to read it again because of the line about data and privacy', 700,
        'and finally please keep the budget for ads where it is for now we can raise it once we see the first numbers come in on Monday morning', 700,
        'if anything here looks wrong to you just tell me before the call tomorrow and we can fix it then', 600)
    'speed-email'    = @(600, 'hi Sam thanks for the update I can do the review on Thursday afternoon and I will send my notes by the end of the day', 600)
}

# `-File` passes a comma list as one string.
$Only = @($Only | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$format = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
try {
    foreach ($name in $clips.Keys) {
        if ($Only.Count -gt 0 -and $Only -notcontains $name) { continue }
        $prompt = New-Object System.Speech.Synthesis.PromptBuilder
        foreach ($part in $clips[$name]) {
            if ($part -is [int]) { $prompt.AppendBreak([TimeSpan]::FromMilliseconds($part)) } else { $prompt.AppendText($part) }
        }
        $file = Join-Path $Out "$name.wav"
        $synth.SetOutputToWaveFile($file, $format)
        $synth.Speak($prompt)
        $synth.SetOutputToNull()
        Write-Host "wrote $file"
    }
} finally {
    $synth.Dispose()
}
