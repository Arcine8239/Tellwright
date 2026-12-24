//! A model file the user picked for a built-in text feature: checked before it is saved or loaded,
//! so a wrong file is told at once and not after a failed llama-server start.

use super::Recorded;
use anyhow::{bail, ensure, Context};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

/// How much of the file's header is read to find the two values needed. They sit before the word
/// list, which is most of a header.
const HEADER_BYTES: u64 = 32 * 1024 * 1024;
const LONGEST_NAME: u64 = 64 * 1024;
const GIB: u64 = 1024 * 1024 * 1024;

/// What the file says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gguf {
    pub architecture: String,
    /// The most text the model was made to read at once.
    pub context: Option<u32>,
    pub bytes: u64,
}

/// Whether a model name is a file the user picked (a full path) and not a manifest name.
pub(crate) fn is_file_model(model: &str) -> bool {
    Path::new(model).is_absolute()
}

/// What a path that isn't on this PC is refused with.
pub const NOT_ON_THIS_PC: &str = "pick a model file on a drive of this PC";

/// Whether `path` is written as a full path on a drive letter (`C:\` or `C:/`), from its text
/// alone. Network shares (`\\server\share`, `//server/share`, `\\?\UNC\`) and device paths
/// (`\\.\`, `\\?\`, `\??\`) aren't, however their slashes and letters are mixed.
pub fn names_a_drive(path: &Path) -> bool {
    let text = path.to_string_lossy();
    match text.as_bytes() {
        [letter, b':', b'\\' | b'/', ..] => letter.is_ascii_alphabetic(),
        _ => cfg!(not(windows)) && path.is_absolute(),
    }
}

/// Whether `path` is on one of this PC's own drives: `names_a_drive`, and the letter isn't a
/// network share's. The path itself isn't touched: opening one on a share would sign in to its
/// server.
pub fn on_this_pc(path: &Path) -> bool {
    names_a_drive(path) && !on_a_mapped_share(path)
}

#[cfg(not(windows))]
fn on_a_mapped_share(_: &Path) -> bool {
    false
}

/// The windows feature with GetDriveTypeW isn't enabled, so it is looked up in kernel32 at run time.
/// If that fails, the answer is yes and the file is refused.
#[cfg(windows)]
fn on_a_mapped_share(path: &Path) -> bool {
    use windows::core::{s, w, PCWSTR};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    type GetDriveTypeW = unsafe extern "system" fn(PCWSTR) -> u32;
    const DRIVE_REMOTE: u32 = 4;
    let letter = path.to_string_lossy().encode_utf16().next();
    let Some(letter) = letter else { return true };
    let root = [letter, u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: GetProcAddress returned kernel32's documented GetDriveTypeW, whose one argument is a
    // NUL-ended path; `root` outlives the call.
    unsafe {
        let Ok(kernel32) = GetModuleHandleW(w!("kernel32.dll")) else {
            return true;
        };
        let Some(address) = GetProcAddress(kernel32, s!("GetDriveTypeW")) else {
            return true;
        };
        let get_drive_type: GetDriveTypeW = std::mem::transmute(address);
        get_drive_type(PCWSTR(root.as_ptr())) == DRIVE_REMOTE
    }
}

/// Reads a picked file's header. The errors are for the user.
pub fn read_gguf(path: &Path) -> anyhow::Result<Gguf> {
    ensure!(on_this_pc(path), NOT_ON_THIS_PC);
    let file = File::open(path).context("the model file can't be opened")?;
    let meta = file.metadata().context("the model file can't be read")?;
    ensure!(meta.is_file(), "that isn't a file");
    let mut r = Header(BufReader::new(file).take(HEADER_BYTES));
    let mut magic = [0u8; 4];
    let known = r.0.read_exact(&mut magic).is_ok() && &magic == b"GGUF";
    ensure!(known, "that isn't a GGUF model file");
    let found = r
        .values()
        .context("the model file is damaged or not finished downloading")?;
    let Some(architecture) = found.0 else {
        bail!("the model file doesn't say what model it is");
    };
    let not_text = ["clip", "bert", "whisper", "t5encoder"];
    ensure!(
        !not_text.iter().any(|n| architecture.contains(n)),
        "that file ({architecture}) isn't a model that writes text"
    );
    Ok(Gguf {
        architecture,
        context: found.1,
        bytes: meta.len(),
    })
}

struct Header<R: Read>(R);

impl<R: Read> Header<R> {
    /// The architecture and its context length.
    fn values(&mut self) -> anyhow::Result<(Option<String>, Option<u32>)> {
        ensure!(self.u32()? >= 2, "an old GGUF version");
        let _tensors = self.u64()?;
        let count = self.u64()?;
        let (mut architecture, mut context) = (None, None);
        for _ in 0..count {
            let key = self.text()?;
            let kind = self.u32()?;
            if key == "general.architecture" && kind == 8 {
                architecture = Some(self.text()?.to_ascii_lowercase());
            } else if key.ends_with(".context_length") && matches!(kind, 4 | 10) {
                let n = if kind == 4 {
                    u64::from(self.u32()?)
                } else {
                    self.u64()?
                };
                context = u32::try_from(n).ok();
            } else if architecture.is_some() && key.starts_with("tokenizer.") {
                break;
            } else {
                self.skip(kind)?;
            }
            if architecture.is_some() && context.is_some() {
                break;
            }
        }
        Ok((architecture, context))
    }

    fn skip(&mut self, kind: u32) -> anyhow::Result<()> {
        if kind == 8 {
            let n = self.u64()?;
            return self.pass(n);
        }
        if kind != 9 {
            return self.pass(size(kind)?);
        }
        let (item, count) = (self.u32()?, self.u64()?);
        if item != 8 {
            return self.pass(size(item)?.checked_mul(count).context("a broken list")?);
        }
        for _ in 0..count {
            let n = self.u64()?;
            self.pass(n)?;
        }
        Ok(())
    }

    fn pass(&mut self, n: u64) -> anyhow::Result<()> {
        let passed = std::io::copy(&mut (&mut self.0).take(n), &mut std::io::sink())?;
        ensure!(passed == n, "cut short");
        Ok(())
    }

    fn text(&mut self) -> anyhow::Result<String> {
        let n = self.u64()?;
        ensure!(n <= LONGEST_NAME, "a broken name");
        let mut bytes = vec![0u8; n as usize];
        self.0.read_exact(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn u32(&mut self) -> anyhow::Result<u32> {
        let mut b = [0u8; 4];
        self.0.read_exact(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    fn u64(&mut self) -> anyhow::Result<u64> {
        let mut b = [0u8; 8];
        self.0.read_exact(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
}

/// The bytes one value of a fixed-size kind takes.
fn size(kind: u32) -> anyhow::Result<u64> {
    Ok(match kind {
        0 | 1 | 7 => 1,
        2 | 3 => 2,
        4..=6 => 4,
        10..=12 => 8,
        _ => bail!("an unknown kind of value"),
    })
}

impl Recorded {
    /// This launch setting with the user's own model file: no draft model (it fits one model only),
    /// and the context `context_tokens` asks for (else this setting's), never more than the file
    /// can read.
    pub fn with_file(&self, path: &Path, context_tokens: Option<u32>) -> anyhow::Result<Recorded> {
        let file = read_gguf(path)?;
        let most = file.context.unwrap_or(u32::MAX);
        let ctx_size = context_tokens.unwrap_or(self.ctx_size).min(most);
        ensure!(
            ctx_size >= 2048,
            "this model reads only {ctx_size} tokens at once, too few for Tellwright"
        );
        let drafted = |s: &String| s.starts_with("draft");
        let spec_type = self.spec_type.clone().filter(|s| !drafted(s));
        Ok(Recorded {
            model: path.to_string_lossy().into_owned(),
            draft: None,
            spec_draft_n_max: None,
            spec_type,
            ctx_size,
            // shortcut: an estimate (the file, an eighth for buffers, 1 GiB of memory per 8,192
            // tokens); read the layer sizes from the header if it refuses models that would fit.
            need_bytes: file.bytes + file.bytes / 8 + GIB * u64::from(ctx_size) / 8192,
            ..self.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Roles;

    fn text(s: &str) -> Vec<u8> {
        [&(s.len() as u64).to_le_bytes()[..], s.as_bytes()].concat()
    }

    fn header(arch: &str, context: u32) -> Vec<u8> {
        let mut b = b"GGUF".to_vec();
        b.extend(3u32.to_le_bytes());
        b.extend(0u64.to_le_bytes());
        b.extend(4u64.to_le_bytes());
        // A list of names and a number to skip on the way.
        b.extend([text("general.tags"), 9u32.to_le_bytes().to_vec()].concat());
        b.extend([&8u32.to_le_bytes()[..], &2u64.to_le_bytes()[..]].concat());
        b.extend([text("one"), text("two")].concat());
        b.extend(
            [
                text("general.architecture"),
                8u32.to_le_bytes().to_vec(),
                text(arch),
            ]
            .concat(),
        );
        b.extend(
            [
                text("general.file_type"),
                4u32.to_le_bytes().to_vec(),
                vec![1, 0, 0, 0],
            ]
            .concat(),
        );
        b.extend(text(&format!("{arch}.context_length")));
        b.extend([4u32.to_le_bytes(), context.to_le_bytes()].concat());
        b
    }

    fn file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("whisper-gguf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_text_models_header_is_read() {
        let got = read_gguf(&file("ok.gguf", &header("qwen3", 40960))).unwrap();
        assert_eq!(
            (got.architecture.as_str(), got.context),
            ("qwen3", Some(40960))
        );
    }

    #[test]
    fn a_wrong_file_says_why() {
        let whole = header("llama", 4096);
        for (name, bytes, why) in [
            ("a.gguf", b"PK\x03\x04 a zip".to_vec(), "isn't a GGUF"),
            ("b.gguf", Vec::new(), "isn't a GGUF"),
            ("c.gguf", whole[..60].to_vec(), "damaged"),
            (
                "d.gguf",
                header("clip", 77),
                "isn't a model that writes text",
            ),
        ] {
            let e = format!("{:#}", read_gguf(&file(name, &bytes)).unwrap_err());
            assert!(e.contains(why), "{name}: {e}");
        }
    }

    /// Refused from the text alone, so no server is ever asked.
    #[cfg(windows)]
    #[test]
    fn only_a_full_path_on_a_drive_is_opened() {
        for path in [
            "",
            "model.gguf",
            r"C:model.gguf",
            r"\models\m.gguf",
            r"\\server\share\m.gguf",
            "//server/share/m.gguf",
            r"\/server/share\m.gguf",
            r"/\server\share\m.gguf",
            r"\\localhost\C$\m.gguf",
            r"\\?\UNC\server\share\m.gguf",
            r"\\?\unc\Server\share\m.gguf",
            "//?/UnC/server/share/m.gguf",
            r"\\.\UNC\server\share\m.gguf",
            r"\\?\C:\m\m.gguf",
            "//?/c:/m/m.gguf",
            r"\\.\C:\m\m.gguf",
            r"\\.\PhysicalDrive0",
            "//./pipe/m",
            r"\??\C:\m\m.gguf",
            r"\\?\GLOBALROOT\Device\Mup\server\share\m.gguf",
            "file://server/share/m.gguf",
            "https://example.com/m.gguf",
        ] {
            assert!(!names_a_drive(Path::new(path)), "{path}");
            let e = read_gguf(Path::new(path)).unwrap_err().to_string();
            assert_eq!(e, NOT_ON_THIS_PC, "{path}");
        }
        for path in [r"C:\m\m.gguf", "c:/m/m.gguf", r"d:/M\m.GGUF"] {
            assert!(names_a_drive(Path::new(path)), "{path}");
        }
        assert!(on_this_pc(&std::env::temp_dir()));
    }

    #[test]
    fn a_picked_file_replaces_the_model_its_draft_and_its_context() {
        let meeting = Roles::load().unwrap().meeting;
        assert!(meeting.draft.is_some());
        let path = file("small.gguf", &header("llama", 4096));
        let r = meeting.with_file(&path, None).unwrap();
        assert_eq!((r.draft.as_deref(), r.spec_type.as_deref()), (None, None));
        assert_eq!(r.ctx_size, 4096, "never more than the file can read");
        assert!(r.need_bytes > 0 && is_file_model(&r.model) && !is_file_model(&meeting.model));
        let files = crate::llm::ModelFiles::recorded(&r, Path::new("unused")).unwrap();
        assert_eq!((files.model, files.draft), (path, None));
        let big = file("big.gguf", &header("llama", 131072));
        assert_eq!(
            meeting.with_file(&big, None).unwrap().ctx_size,
            8192,
            "as today"
        );
        assert_eq!(
            meeting.with_file(&big, Some(16384)).unwrap().ctx_size,
            16384
        );
        let tiny = file("tiny.gguf", &header("llama", 1024));
        assert!(meeting.with_file(&tiny, None).is_err());
    }
}
