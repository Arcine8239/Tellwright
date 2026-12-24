//! The launch settings recorded in `app/ai/models/recorded.toml`: one per text model role (t6
//! Task 15, decision 41): `[dictation]`, resident in work mode, and `[meeting]`, loaded for meeting
//! notes; plus `rulesheet_on`, which of the two runs the weekly rulesheet.

use super::Role;
use anyhow::Context;
use serde::Deserialize;

const RECORDED: &str = include_str!("../../models/recorded.toml");
const MANIFEST: &str = include_str!("../../models/manifest.toml");

/// The text model's launch setting, every llama-server flag as measured. `model` and `draft` are
/// manifest names (`manifest.toml`); `Recorded::file` gives the file each one is saved as.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Recorded {
    pub model: String,
    #[serde(default)]
    pub draft: Option<String>,
    #[serde(default)]
    pub swa_full: bool,
    #[serde(default)]
    pub prefix_reuse: bool,
    pub ctx_size: u32,
    pub need_bytes: u64,
    /// The KV cache type, "f16" or "q8_0".
    pub kv_type: String,
    pub n_gpu_layers: u32,
    pub flash_attn: bool,
    /// llama.cpp's own memory refit; the spike measured with it off.
    pub fit: bool,
    pub parallel: u32,
    /// The speculative decoding type used with `draft` (e.g. "draft-mtp").
    #[serde(default)]
    pub spec_type: Option<String>,
    #[serde(default)]
    pub spec_draft_n_max: Option<u32>,
    /// `--spec-ngram-simple-size-n` for `spec_type = "ngram-simple"` (planner decision 52).
    #[serde(default)]
    pub spec_ngram_size_n: Option<u32>,
    /// `--spec-ngram-simple-size-m` for `spec_type = "ngram-simple"`.
    #[serde(default)]
    pub spec_ngram_size_m: Option<u32>,
    /// This model's temperature for a light edit (decision 43); `None` is 0.2.
    #[serde(default)]
    pub light_temperature: Option<f32>,
    /// This model's temperature for a styled rewrite (decision 43); `None` is 0.8.
    #[serde(default)]
    pub styled_temperature: Option<f32>,
}

/// Both text models' launch settings and which one runs the weekly rulesheet.
#[derive(Debug, Clone, PartialEq)]
pub struct Roles {
    pub dictation: Recorded,
    pub meeting: Recorded,
    pub rulesheet_on: Role,
}

impl Roles {
    /// The recorded settings, embedded at build time (`$env:WHISPER_RECORDED` names a file to use
    /// instead).
    pub fn load() -> anyhow::Result<Roles> {
        match std::env::var_os("WHISPER_RECORDED") {
            Some(p) if !p.is_empty() => {
                let text = std::fs::read_to_string(&p).with_context(|| {
                    format!(
                        "reading the text model's launch setting {}",
                        p.to_string_lossy()
                    )
                })?;
                Roles::parse(&text).with_context(|| format!("in {}", p.to_string_lossy()))
            }
            _ => Roles::parse(RECORDED),
        }
    }

    /// `[dictation]` and `[meeting]` sections, or one flat setting (an older override file) for
    /// both roles, with the rulesheet on dictation.
    pub fn parse(text: &str) -> anyhow::Result<Roles> {
        let table: toml::Table = toml::from_str(text).context("recorded.toml is not valid")?;
        if !table.contains_key("dictation") && !table.contains_key("meeting") {
            let r = Recorded::parse(text)?;
            return Ok(Roles {
                dictation: r.clone(),
                meeting: r,
                rulesheet_on: Role::Dictation,
            });
        }
        #[derive(Deserialize)]
        struct File {
            dictation: Recorded,
            meeting: Recorded,
            rulesheet_on: Role,
        }
        let f: File = toml::from_str(text).context("recorded.toml is not valid")?;
        Ok(Roles {
            dictation: f.dictation.checked().context("recorded.toml [dictation]")?,
            meeting: f.meeting.checked().context("recorded.toml [meeting]")?,
            rulesheet_on: f.rulesheet_on,
        })
    }

    pub fn get(&self, role: Role) -> &Recorded {
        match role {
            Role::Dictation => &self.dictation,
            Role::Meeting => &self.meeting,
        }
    }
}

impl Recorded {
    /// The dictation model's launch setting (the one work mode keeps loaded): `Roles::load()`'s
    /// `[dictation]`.
    pub fn load() -> anyhow::Result<Recorded> {
        Ok(Roles::load()?.dictation)
    }

    /// One model's setting, as a flat file.
    pub fn parse(text: &str) -> anyhow::Result<Recorded> {
        let r: Recorded = toml::from_str(text).context("recorded.toml is not valid")?;
        r.checked()
    }

    fn checked(self) -> anyhow::Result<Recorded> {
        let r = self;
        Recorded::file(&r.model)?;
        if let Some(d) = &r.draft {
            Recorded::file(d)?;
        }
        anyhow::ensure!(
            matches!(r.kv_type.as_str(), "f16" | "q8_0"),
            "recorded.toml: kv_type must be f16 or q8_0, got {:?}",
            r.kv_type
        );
        anyhow::ensure!(
            r.ctx_size >= 2048,
            "recorded.toml: ctx_size {} is too small",
            r.ctx_size
        );
        // The queue keeps one cache slot for dictation's prefix; it assumes one request at a time.
        anyhow::ensure!(
            r.parallel == 1,
            "recorded.toml: parallel must be 1 (the queue's rule), got {}",
            r.parallel
        );
        // A speculation type that needs a draft has one, and a draft has a draft-* type (else it
        // loads and goes unused); ngram sizes go with ngram speculation.
        if let Some(spec) = &r.spec_type {
            anyhow::ensure!(
                !spec.starts_with("draft") || r.draft.is_some(),
                "recorded.toml: spec_type {spec:?} needs a draft"
            );
        }
        anyhow::ensure!(
            r.draft.is_none()
                || r.spec_type
                    .as_deref()
                    .is_some_and(|s| s.starts_with("draft")),
            "recorded.toml: a draft needs a draft-* spec_type"
        );
        for (name, n) in [
            ("spec_ngram_size_n", r.spec_ngram_size_n),
            ("spec_ngram_size_m", r.spec_ngram_size_m),
        ] {
            if let Some(n) = n {
                anyhow::ensure!(
                    r.spec_type
                        .as_deref()
                        .is_some_and(|s| s.starts_with("ngram"))
                        && (1..=64).contains(&n),
                    "recorded.toml: {name} = {n} needs an ngram spec_type and a size from 1 to 64"
                );
            }
        }
        // A typo in a temperature fails here, not as odd rewrites later (decision 43).
        for (name, t) in [
            ("light_temperature", r.light_temperature),
            ("styled_temperature", r.styled_temperature),
        ] {
            if let Some(t) = t {
                anyhow::ensure!(
                    (0.0..=2.0).contains(&t),
                    "recorded.toml: {name} must be between 0 and 2, got {t}"
                );
            }
        }
        Ok(r)
    }

    /// The file a manifest name is saved as in the models folder.
    pub fn file(name: &str) -> anyhow::Result<String> {
        #[derive(Deserialize)]
        struct Manifest {
            model: Vec<Entry>,
        }
        #[derive(Deserialize)]
        struct Entry {
            name: String,
            file: String,
        }
        let manifest: Manifest = toml::from_str(MANIFEST).context("manifest.toml is not valid")?;
        manifest
            .model
            .into_iter()
            .find(|e| e.name == name)
            .map(|e| e.file)
            .with_context(|| format!("{name} is not in manifest.toml"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_the_spike_setting() {
        // P0-SPIKE's E4B setting is the meeting model's now (planner decision 52).
        let r = Roles::load().unwrap().meeting;
        assert_eq!(
            (r.model.as_str(), r.draft.as_deref()),
            ("gemma-4-e4b-q4", Some("gemma-4-e4b-mtp-draft"))
        );
        assert_eq!(
            (r.ctx_size, r.kv_type.as_str(), r.swa_full, r.prefix_reuse),
            (8192, "f16", false, true)
        );
        assert_eq!(
            (r.n_gpu_layers, r.flash_attn, r.fit, r.parallel),
            (99, true, false, 1)
        );
        assert_eq!(
            (r.spec_type.as_deref(), r.spec_draft_n_max),
            (Some("draft-mtp"), Some(4))
        );
        assert_eq!(r.need_bytes, 6_386_876_416);
        assert_eq!(
            Recorded::file(&r.model).unwrap(),
            "gemma-4-E4B-it-UD-Q4_K_XL.gguf"
        );
        assert_eq!(
            Recorded::file("gemma-4-e4b-mtp-draft").unwrap(),
            "mtp-gemma-4-E4B-it.gguf"
        );
    }

    /// t6 Task 15: both roles are recorded; until the pick both name E4B (rule 9), and the
    /// rulesheet runs on the dictation model.
    #[test]
    fn records_both_roles() {
        let roles = Roles::load().unwrap();
        assert_eq!(roles.dictation, Recorded::load().unwrap());
        // Planner decision 52: E2B with ngram for dictation, E4B with its MTP draft for meetings.
        assert_eq!(roles.meeting.model, "gemma-4-e4b-q4");
        assert_eq!(roles.dictation.model, "gemma-4-e2b-qat-q4_0");
        assert_eq!(
            Recorded::file(&roles.dictation.model).unwrap(),
            "gemma-4-E2B_q4_0-it.gguf"
        );
        assert_eq!(
            (
                roles.dictation.spec_type.as_deref(),
                roles.dictation.spec_ngram_size_n,
                roles.dictation.spec_ngram_size_m,
                &roles.dictation.draft
            ),
            (Some("ngram-simple"), Some(3), Some(8), &None)
        );
        assert_eq!(roles.meeting.ctx_size, 8192);
        // learn_models passes on E4B, not on E2B (planner decision 52).
        assert_eq!(roles.rulesheet_on, Role::Meeting);
        assert_eq!(roles.get(Role::Meeting), &roles.meeting);
    }

    #[test]
    fn a_flat_setting_is_both_roles_and_a_bad_section_is_named() {
        let flat = "model = \"gemma-4-e4b-q4\"\nctx_size = 4096\nneed_bytes = 1\nn_gpu_layers = 99\nflash_attn = true\nfit = false\nkv_type = \"f16\"\nparallel = 1\n";
        let roles = Roles::parse(flat).unwrap();
        assert_eq!(roles.dictation, roles.meeting);
        let two = format!(
            "rulesheet_on = \"meeting\"\n[dictation]\n{flat}[meeting]\n{}",
            flat.replace("parallel = 1", "parallel = 2")
        );
        let err = format!("{:#}", Roles::parse(&two).unwrap_err());
        assert!(
            err.contains("[meeting]") && err.contains("parallel"),
            "{err}"
        );
    }

    /// Planner decision 52: ngram sizes need ngram speculation; a draft speculation needs a draft.
    #[test]
    fn speculation_settings_are_checked() {
        let base = "model = \"gemma-4-e2b-qat-q4_0\"\nctx_size = 4096\nneed_bytes = 1\nn_gpu_layers = 99\nflash_attn = true\nfit = false\nkv_type = \"f16\"\nparallel = 1\n";
        let ngram = format!(
            "{base}spec_type = \"ngram-simple\"\nspec_ngram_size_n = 3\nspec_ngram_size_m = 8\n"
        );
        let r = Recorded::parse(&ngram).unwrap();
        assert_eq!(
            (r.spec_ngram_size_n, r.spec_ngram_size_m),
            (Some(3), Some(8))
        );
        assert!(Recorded::parse(&format!("{base}spec_ngram_size_n = 3\n")).is_err());
        assert!(Recorded::parse(&ngram.replace("= 8", "= 0")).is_err());
        let err = Recorded::parse(&format!("{base}spec_type = \"draft-mtp\"\n")).unwrap_err();
        assert!(err.to_string().contains("needs a draft"), "{err}");
        let err = Recorded::parse(&format!(
            "{ngram}draft = \"gemma-4-e4b-mtp-draft\"
"
        ))
        .unwrap_err();
        assert!(err.to_string().contains("draft-* spec_type"), "{err}");
    }

    /// Decision 43: a model's own temperatures are read, and an out-of-range one is refused.
    #[test]
    fn temperatures_are_read_and_checked() {
        let base = "model = \"gemma-4-e4b-q4\"\nctx_size = 4096\nneed_bytes = 1\nn_gpu_layers = 99\nflash_attn = true\nfit = false\nkv_type = \"f16\"\nparallel = 1\n";
        let r = Recorded::parse(&format!("{base}light_temperature = 0.1\n")).unwrap();
        assert_eq!(
            (r.light_temperature, r.styled_temperature),
            (Some(0.1), None)
        );
        let err = Recorded::parse(&format!("{base}styled_temperature = 8.0\n")).unwrap_err();
        assert!(err.to_string().contains("styled_temperature"), "{err}");
        assert!(Recorded::parse(&format!("{base}light_temperature = -0.5\n")).is_err());
    }

    #[test]
    fn rejects_bad_settings() {
        let base = "model = \"gemma-4-e4b-q4\"\nctx_size = 4096\nneed_bytes = 1\nn_gpu_layers = 99\nflash_attn = true\nfit = false\n";
        assert!(Recorded::parse(&format!("{base}kv_type = \"f16\"\nparallel = 1\n")).is_ok());
        assert!(
            Recorded::parse(&format!("{base}kv_type = \"q4\"\nparallel = 1\n")).is_err(),
            "kv_type"
        );
        assert!(
            Recorded::parse(&format!("{base}kv_type = \"f16\"\nparallel = 2\n")).is_err(),
            "parallel"
        );
        let bad_model = base.replace("gemma-4-e4b-q4", "nope");
        assert!(
            Recorded::parse(&format!("{bad_model}kv_type = \"f16\"\nparallel = 1\n")).is_err(),
            "model"
        );
    }
}
