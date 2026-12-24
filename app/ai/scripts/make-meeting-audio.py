"""Renders the 31-minute meeting as the two tracks a meeting records, for the full-pipeline timing.

The dense eval meeting (app/ai/evals/meeting-dense: about 4,400 spoken words over 31 minutes) is
rendered, each line spoken at its start time: the user's lines on mic.wav, everyone else's on call.wav. Both files are 16 kHz mono
16-bit, the format the recorder writes. The speech comes from Windows' built-in speech synthesis
(System.Speech, so nothing is downloaded), with a voice and a rate for each speaker.

The script also writes meeting.json. It holds the joined notes, the flag click times (ms), the
length (ms) and the user's name: the meeting `full_pipeline_timing` (app/core, meeting::tests)
records before it copies this audio in.

Usage: python app/ai/scripts/make-meeting-audio.py <out dir>
"""
import array
import json
import os
import shutil
import subprocess
import sys
import tomllib
import wave

HERE = os.path.dirname(os.path.abspath(__file__))
EVALS = os.path.join(HERE, "..", "evals", "meeting")
FILES = ["../meeting-dense/long-review.toml"]
RATE = 16_000
# Speaking rates (System.Speech: -10 to 10), so the voices of one gender still differ a little.
RATES = [0, 2, -1, 1]

SPEAK = r"""
param([string]$Lines)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$fmt = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000,
    [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$probe = New-Object System.Speech.Synthesis.SpeechSynthesizer
$voices = @($probe.GetInstalledVoices() | Where-Object { $_.Enabled } | ForEach-Object { $_.VoiceInfo.Name })
$probe.Dispose()
foreach ($l in (Get-Content -Raw -Encoding UTF8 $Lines | ConvertFrom-Json)) {
    $s = New-Object System.Speech.Synthesis.SpeechSynthesizer
    $s.SelectVoice($voices[$l.voice % $voices.Count])
    $s.Rate = $l.rate
    $s.SetOutputToWaveFile($l.path, $fmt)
    $s.Speak($l.text)
    $s.Dispose()
}
"""


def ms(t):
    m, s = t.split(":")
    return (int(m) * 60 + int(s)) * 1000


def read_pcm(path):
    with wave.open(path, "rb") as w:
        assert (w.getnchannels(), w.getsampwidth(), w.getframerate()) == (1, 2, RATE), path
        pcm = array.array("h")
        pcm.frombytes(w.readframes(w.getnframes()))
        return pcm


def write_pcm(path, pcm):
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(pcm.tobytes())


def main():
    out = os.path.abspath(sys.argv[1])
    lines_dir = os.path.join(out, "lines")
    os.makedirs(lines_dir, exist_ok=True)
    meetings = []
    for name in FILES:
        with open(os.path.join(EVALS, name), "rb") as f:
            meetings.append(tomllib.load(f))
    users = {m["user"] for m in meetings}
    assert len(users) == 1, users
    user = users.pop()

    speakers = {}
    jobs = []
    for mi, m in enumerate(meetings):
        for li, (start, who, text) in enumerate(m["segments"]):
            n = speakers.setdefault(who, len(speakers))
            path = os.path.join(lines_dir, f"{mi}-{li:03}.wav")
            jobs.append({"path": path, "text": text, "voice": n, "rate": RATES[(n // 2) % len(RATES)]})
    with open(os.path.join(out, "lines.json"), "w", encoding="utf-8") as f:
        json.dump(jobs, f)
    with open(os.path.join(out, "speak.ps1"), "w", encoding="utf-8-sig") as f:
        f.write(SPEAK)
    subprocess.run(
        ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
         os.path.join(out, "speak.ps1"), "-Lines", os.path.join(out, "lines.json")],
        check=True,
    )

    placed = []  # (track, start sample, pcm)
    notes, flags = [], []
    off = 0
    for mi, m in enumerate(meetings):
        end = 0
        for li, (start, who, _text) in enumerate(m["segments"]):
            pcm = read_pcm(os.path.join(lines_dir, f"{mi}-{li:03}.wav"))
            at = off + ms(start)
            placed.append(("mic" if who == user else "call", at * RATE // 1000, pcm))
            end = max(end, at + len(pcm) * 1000 // RATE)
        flags += [off + ms(f) for f in m.get("flags", [])]
        notes.append(m.get("notes", "").strip())
        off = -(-end // 60_000) * 60_000
    length_ms = end + 2_000
    n = length_ms * RATE // 1000
    tracks = {"mic": array.array("h", bytes(2 * n)), "call": array.array("h", bytes(2 * n))}
    for track, at, pcm in placed:
        t = tracks[track]
        for i, v in enumerate(pcm):
            if at + i < n:
                t[at + i] = max(-32768, min(32767, t[at + i] + v))
    write_pcm(os.path.join(out, "mic.wav"), tracks["mic"])
    write_pcm(os.path.join(out, "call.wav"), tracks["call"])
    with open(os.path.join(out, "meeting.json"), "w", encoding="utf-8") as f:
        json.dump({"user": user, "notes": "\n".join(notes) + "\n", "flags_ms": flags,
                   "length_ms": length_ms, "speakers": len(speakers), "lines": len(placed)}, f, indent=1)
    shutil.rmtree(lines_dir)
    print(f"{len(placed)} lines, {len(speakers)} speakers, {length_ms / 60_000:.1f} min -> {out}")


if __name__ == "__main__":
    main()
