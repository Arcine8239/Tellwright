<p align="center"><img src="pictures/tellwright-icon.svg" width="96" alt=""></p>

# Tellwright

Tellwright types what you say into any Windows app, takes notes in your meetings and does jobs on websites for you.
Your voice is turned into text on your own computer. English only.

<p align="center"><img src="pictures/pill.png" width="700" alt="An email being dictated: a small panel under the text box shows the words as they are spoken"></p>

- **Dictation.** Press a key in any text box, speak, watch the words appear. They are tidied for the place you are
  writing (email, chat, notes). Nothing goes into the box until you accept it.
- **Meeting notes.** A notepad beside your call, then a transcript with the speakers named and a summary built around
  your own notes.
  Summaries are written by an AI model and can get a detail or a task's owner wrong: check them against the transcript.
- **Agent.** Spoken or typed jobs done in your browser, asking you before anything that matters, and a dashboard it
  fills in.
  The agent is an AI and can get facts wrong: check what it tells you before you rely on it.

<p align="center"><img src="pictures/meeting.png" width="700" alt="A finished meeting with its summary and a list of tasks and who has each"></p>

<p align="center"><img src="pictures/agent-ask.png" width="700" alt="The agent waiting for Allow or Deny before it clicks Send on an email"></p>

<details>
<summary>More pictures</summary>

<p align="center"><img src="pictures/dictation.png" width="700" alt="The Dictation page with its writing styles"></p>

<p align="center"><img src="pictures/agent.png" width="700" alt="The Agent page with two jobs waiting for an answer"></p>

<p align="center"><img src="pictures/agent-menu.png" width="360" alt="The agent menu: the job running now, earlier jobs, and buttons to talk, note, time and record"></p>

<p align="center"><img src="pictures/home-dark.png" width="700" alt="The dashboard in the dark theme"></p>

</details>

**On this page:** [Is my data private?](#is-my-data-private) · [Before you start](#before-you-start) ·
[Install it](#install-it) · [The first run](#the-first-run) · [First use](#first-use) · [Adding a key](#adding-a-key) ·
[Your own model](#using-your-own-model-ollama-lm-studio) · [Updating](#updating) · [Uninstalling](#uninstalling) ·
[Common problems](#common-problems) · [For developers](#for-developers) · [What has been run](#what-has-been-run) ·
[Licence](#licence-and-credits)

## Is my data private?

With the Full download, dictation, writing and meetings run on your PC. With the Speech download (step 3), your voice
is still turned into text on your PC, but writing is done by your own server or an online provider you set up: an
online provider is sent the text it works on.

**The agent does not.** It is set to use Anthropic's online service from the start. It can only do so once your PC has
an Anthropic API key for it (saved in the app, or in the `WHISPER_ANTHROPIC_API_KEY` environment variable<!-- @@STORED@@ -->). Then each
job sends Anthropic your request, what the agent reads in the browser, and any of your notes or dashboard it looks up.
You can point it at a server of your own instead.

Every other feature goes online only if you switch that feature yourself, and the app asks before the first send.

## Before you start

- Windows 11, 64-bit, and a microphone.
- Memory, our estimate: 8 GB for speech only, with little else open. For the full set, 16 GB works for dictation and
  for meetings with little else open; 32 GB is comfortable, and the only size tested
  ([what each download needs](#3-choose-where-the-ai-runs)). Only built-in AMD graphics has been tried; other hardware
  is untested.
- An internet connection for the downloads, and time: there is no ready-made installer, so you build it yourself.

## Install it

**You need free disk space:** about 30 GB with the Full download, or about 22 GB with the Speech download (step 3), both
our estimates. The build folder is about 7 GB; the models and the build tools take the rest.

You will type commands into **PowerShell** (press Start, type `powershell`, press Enter). Copy one block at a time and
wait for it to finish. The list under "What has been run" says which of these commands have been tried.

### 1. Install the tools

Git, to download the code:

```powershell
winget install --id Git.Git -e
```

Node.js, 22.18 or newer:

```powershell
winget install --id OpenJS.NodeJS.LTS -e
```

Rust:

```powershell
winget install --id Rustlang.Rustup -e
```

Visual Studio Build Tools with the C++ part (a large download):

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

Now **close PowerShell and open it again**, so it finds the new tools. You do not need to change any Windows setting:
the commands below say `npm.cmd` rather than `npm`, because Windows blocks the script behind the short name.

### 2. Download the code

```powershell
git clone https://github.com/Arcine8239/Tellwright.git "$env:USERPROFILE\Tellwright"
```

```powershell
cd "$env:USERPROFILE\Tellwright"
```

### 3. Choose where the AI runs

The models are the part that understands you. They are not in the code. Turning your voice into text, and telling
speakers apart in meetings, always happens on your PC, so everyone downloads the models for that. What you choose is
where **writing** runs: tidied dictation, drafts, the weekly rulesheet and meeting summaries.

| | Speech only | Full (recommended) |
|---|---|---|
| Where writing runs | your own server or an online provider | your PC |
| Download | 1.84 GB | 10.45 GB |
| Models on disk | 2.06 GB | 10.74 GB |
| Most memory the app's models use | about 2.5 GB while dictating, 3.8 GB while a finished meeting is turned into text | about 6.5 GB while dictating, 9.4 GB in a meeting, 10.6 GB while a finished meeting is written up (14.6 GB if you dictate at that moment) |
| What kind of PC (our estimate) | 8 GB of memory, no graphics needed | 16 GB works for dictation and for meetings with little else open; 32 GB is comfortable, and the only size tested. Tried with built-in AMD graphics |

These are the models' own figures, without the app's windows, Windows or your other programs. They were measured on one
PC: a Ryzen 7 8845HS with its built-in Radeon 780M graphics and 32 GB of memory. The last row is an estimate. A very
long meeting may need somewhat more. With work mode off, no model stays loaded. Models take a few seconds to load,
longer right after the PC starts.

Run **one** of these two commands. Each file is checked. If it stops, run it again and it carries on.

**Full (recommended).** Writing runs on your PC too. About 15 minutes on a 100 Mbit/s line, over an hour on 20 Mbit/s.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File app/ai/scripts/fetch-models.ps1
```

**Speech only.** The minimum for everyone. Writing runs on your own server or with an online provider, which you set up
in the app:

- **Your own model** through Ollama, LM Studio or another server that speaks OpenAI's format: see
  [Using your own model](#using-your-own-model-ollama-lm-studio).
- **An online provider** with your key: see [Adding a key](#adding-a-key). It charges you for use.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File app/ai/scripts/fetch-models.ps1 -Set Speech
```

Gemma 4 E4B is our recommended model and the baseline we built Tellwright around. For the best results use it, or a
model rated higher. Weaker models make more mistakes in drafts and summaries. The larger Gemma 4 26B is in neither
download; it would need about 15 GB of memory (an estimate from the size of its files, not measured).

We built and used Tellwright with the Full download. We have not tried the Speech download with a real server or
provider account. To move from Speech to Full later, run the first command: only what is missing is downloaded, about
8.6 GB. In the app, **Settings**, **AI models** says where each writing feature runs.

#### What each model costs

| Model (licence) | What it does | Downloaded with | Download | Memory loaded, most at work | Graphics |
|---|---|---|---|---|---|
| NVIDIA Nemotron Speech Streaming (NVIDIA Open Model License) | live words as you speak | both | 0.46 GB | 0.72, 0.81 GB | not used |
| NVIDIA Parakeet TDT 0.6B v2 (CC-BY-4.0) | final text of a dictation | both | 0.66 GB | 0.71, 1.76 GB | not used |
| NVIDIA Parakeet TDT 0.6B v3 (CC-BY-4.0) | meeting transcript | both | 0.67 GB | 0.73, 1.28 GB | not used |
| Silero VAD and pyannote (MIT), CAM++ (Apache-2.0) | hears when someone speaks, tells speakers apart | both | 0.04 GB | 0.15, 0.41 GB | not used |
| sherpa-onnx (Apache-2.0) | runs the speech models | both | 0.01 GB | in the rows above | not used |
| Gemma 4 E2B (Apache-2.0) | tidies dictation, writes drafts | Full | 3.35 GB | 3.93, 4.00 GB | used (Vulkan) |
| Gemma 4 E4B with its draft model (Apache-2.0) | meeting summaries, weekly rulesheet | Full | 5.22 GB | 6.26, 6.83 GB | used (Vulkan) |
| llama.cpp (MIT) | runs the Gemma models | Full | 0.04 GB | in the two rows above | used (Vulkan) |

Only the Gemma models use the graphics chip. Built-in graphics use the PC's normal memory, so what they take there is
already in the memory figures: don't add it on top. A PC with its own graphics card splits this differently; that was
not measured. The figures in the first table are these rows added up, not
measured together.

They go to `Whisper-models` in your user folder, or the folder the `WHISPER_MODELS` environment variable names. <!-- @@STORED@@ -->

The final-transcript files come from the sherpa-onnx author's int8 copies on Hugging Face, each at one fixed version:
[v2](https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8) and
[v3](https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8).

**NVIDIA licence.** The live-words model is under the
[NVIDIA Open Model License](https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-open-model-license/), which
is not an open-source licence. Read it before you use the model. Licensed by NVIDIA Corporation under the NVIDIA Open
Model License.

### 4. Build it

In the code folder, one command does all of this step:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/setup.ps1
```

It checks what is needed and says plainly what is missing, switches on the C++ tools, fetches what the code depends on,
builds, and opens the folder with the installer. The first build takes a long time. `-ExecutionPolicy Bypass` lets this
one script run; it changes no setting on your PC. Then go to step 5.

#### The long way, one command at a time

In the same PowerShell window. First switch on the C++ tools:

```powershell
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -property installationPath
```

```powershell
Import-Module "$vs\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
```

```powershell
Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64'
```

Then say where the speech libraries are:
<!-- @@STORED@@ -->

```powershell
$env:SHERPA_ONNX_LIB_DIR = "$env:USERPROFILE\Whisper-models\sherpa-onnx-lib-v2.0.3\sherpa-onnx-v2.0.3-win-x64-shared-MT-Release-lib\lib"
```

Then fetch what the code depends on:

```powershell
npm.cmd --prefix app/ui ci
```

```powershell
npm.cmd --prefix app/ai/agent ci
```

And build. The first build downloads more and takes a long time.

```powershell
npm.cmd --prefix app/ui run tauri build
```

### 5. Run the installer

It is the file ending in `_x64-setup.exe` in `target\release\bundle\nsis`. Open that folder:

```powershell
explorer target\release\bundle\nsis
```

Double-click the installer. It installs for your user only. It is not signed, so Windows may say "Windows protected your
PC": press **More info**, then **Run anyway**.

The installer and Windows still use the app's earlier name, **Whisper**: that is what you will find in the Start menu
and in **Installed apps**. It is Tellwright.

## The first run

A short setup asks you to:

1. check your microphone,
2. choose the keys that start dictation,
3. see how to ask for changes by voice: while dictating, say “hey whisper” and then what you want changed, <!-- @@STORED@@ -->
4. choose when work mode turns off (work mode is what loads the models),
5. let it check the models. If the writing model is not there, choose where writing runs: on this PC (recommended),
   your own server, online, or decide later,
6. add a key for the agent (you can skip this).

Then the app sits by the clock in the taskbar.

<p align="center"><img src="pictures/setup.png" width="700" alt="The first screen of the setup"></p>

<p align="center"><img src="pictures/home.png" width="700" alt="The dashboard: what needs you, notes and a timer"></p>

## First use

Click in any text box, in any app.

1. Press **Ctrl+Alt+D** and speak. A small panel shows your words. (If work mode is off, the app asks you to turn it
   on first.)
2. Press **Enter**. The app tidies what you said and shows a draft.
3. Press **Enter** again to put it in the box.

**Esc** cancels, and nothing is typed. After more than 10 seconds of speech, press it twice.

For the agent (it needs a key, below), press **Ctrl+Alt+A**, say the job, and press **Enter**.

These are the keys the app starts with. You can change them in **Dictation**, **Keybinds**.

## Adding a key

Only needed for the agent, or for a feature you choose to run online. The company that owns the key charges you for use.

1. Open **Settings**, **AI models**.
2. Press **Change** beside the feature.
3. Under **Where it runs**, choose **Online** and pick the provider.
4. Paste the key into **Key**, then press **Test**. Test sends a short sample that ships with the app, not your words.
5. Press **Save**.

<p align="center"><img src="pictures/ai-models.png" width="700" alt="The AI models page: where each feature runs"></p>

The key is kept in Windows Credential Manager, not in a settings file. For the agent with Anthropic you can instead set
the `WHISPER_ANTHROPIC_API_KEY` environment variable and restart the app. <!-- @@STORED@@ -->

## Using your own model (Ollama, LM Studio)

A local model keeps everything on your PC and costs nothing per use.

1. Install [Ollama](https://ollama.com) or [LM Studio](https://lmstudio.ai) and download a model in it.
2. In LM Studio, also start its server (the **Developer** page). Ollama starts its own.
3. In the app: **Settings**, **AI models**, **Change** beside the feature, **Where it runs**: **Your server**.
4. Pick **Ollama** (`http://localhost:11434/v1`) or **LM Studio** (`http://localhost:1234/v1`), press **Load models**,
   choose one, press **Test**, then **Save**.

This is for writing drafts, the weekly rulesheet, meeting summaries and the agent. Turning speech into text always runs
on your PC. **We have not tested any of this against a real server.** A small local model
will do the agent's jobs much worse than the online one, or not at all.

For a server on another computer in your home, choose **Another address** and type its address. The app warns you that an
`http://` address is not encrypted.

## Updating

There is no automatic update. In PowerShell, in the code folder:

```powershell
git pull
```

Then do step 4 again and run the new installer over the old one. Your settings and notes stay.

## Uninstalling

Windows **Settings**, **Apps**, **Installed apps**, find Tellwright (it is listed under its earlier name, Whisper,
for now), **Uninstall**. <!-- @@STORED@@ --> Three things stay; remove them yourself
if you want them gone:

- your notes (the uninstaller tells you where they are),
- the models, in `Whisper-models` in your user folder, <!-- @@STORED@@ -->
- saved keys: open **Credential Manager**, **Windows Credentials**, and remove the entries starting `Whisper/ai/`. <!-- @@STORED@@ -->

## Common problems

| What you see | What to do |
|---|---|
| "running scripts is disabled on this system" | Type `npm.cmd`, not `npm`. Start a script the way this page does, with `-ExecutionPolicy Bypass`. |
| `git`, `node` or `cargo` "is not recognized" | Close PowerShell and open it again. |
| The build asks for `SHERPA_ONNX_LIB_DIR` | Do step 3 (either command), then use `scripts/setup.ps1`, or set the variable (step 4) in the same window. |
| The build cannot find CMake or a compiler | Use `scripts/setup.ps1`, or run the three C++ tools lines in step 4 and build again. |
| `'vswhere.exe' is not recognized` while switching on the C++ tools | Nothing: the tools still switch on. |
| Windows blocks the installer or the app and offers no "Run anyway" | Smart App Control is on. It blocks unsigned programs. |
| The microphone is silent | Windows **Settings**, **Privacy & security**, **Microphone**: allow desktop apps. |
| The dictation keys do nothing | Another app uses the same keys. Pick other keys in the app. |
| The model download stops | Run the same command again. It carries on. |

## For developers

| Folder | What is in it |
|---|---|
| `app/core` | The Windows app (Rust, Tauri) |
| `app/ai` | Running the models (Rust) |
| `app/ai/agent` | The agent, a small Node program |
| `app/ui` | The screens (React) |

`cargo test`, `npm.cmd --prefix app/ui test` and `npm.cmd --prefix app/ai/agent test` run the tests. See
[CONTRIBUTING.md](CONTRIBUTING.md) and [DESIGN.md](DESIGN.md).

## What has been run

**Not every command on this page has been run from a clean copy.** So far:

| Commands | Run? |
|---|---|
| The C++ tools lines (step 4) and `npm.cmd ... ci` | Yes, on the test PC, from a clean copy, in a PowerShell with Windows' default script setting, without a network (`--offline`) |
| The speech libraries variable (step 4) | Yes, on the test PC |
| `scripts/setup.ps1` (step 4), which runs `npm.cmd ... tauri build` | Yes, on the test PC: the whole build from a fresh copy of the code, with empty download caches |
| `explorer` and the installer (step 5) | Not yet |
| `fetch-models.ps1` (step 3) | Yes, into an empty folder: every download but the three Gemma files, which the test PC already had. `-Set Speech` takes part of that same list; it has not been run as a download of its own |
| `winget` (step 1) | No |
| `git clone` and `git pull` (steps 2 and Updating) | Not yet with the finished code |
| `cargo test` and `npm.cmd ... test` (For developers) | Not from a clean copy |

## The agent's terms

The agent is built on the Claude Agent SDK, which is not open source: npm downloads it, and its use is under
[Anthropic's terms](https://code.claude.com/docs/en/legal-and-compliance). Pointing it at any other server is not covered
by those pages.

Using the agent means using Anthropic's service under their
[terms](https://www.anthropic.com/legal/commercial-terms) and [usage policy](https://www.anthropic.com/legal/aup).

## Licence and credits

Created by Kshitij Mutyala.

MIT, see `LICENSE`. The app began from [Handy](https://github.com/cjpais/Handy), and keeps its MIT copyright line.
Bundled libraries, models and fonts are credited in `app/core/THIRD-PARTY-NOTICES.md`.
