//! The dashboard block registry. The block catalogue's source of truth is the Component Library's
//! `app/ui/src/blocks/catalogue.json` (a JSON Schema 2020-12 per type); the core validates every
//! block against it, then adds the limits and URL rules of `docs/room/plans/t8-blocks.md`.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

/// The Component Library's generated catalogue (`npm run blocks:catalogue`).
const CATALOGUE: &str = include_str!("../../../ui/src/blocks/catalogue.json");

/// Why a dashboard op was refused. `code()` is the text sent back in `op_result.error`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpError {
    UnknownType,
    TooLarge,
    BadUrl,
    Invalid(String),
    WrongBlockType,
    NotFound,
    NeedsApproval,
    /// An edit based on an older version of the block (compare-and-swap).
    Stale,
    /// A file card's path resolves outside Whisper's folders (decision 15).
    PathOutsideWhisper,
    /// d197: the database failed. Its code is the one storage failures always had, so the agent
    /// sees no change; the core can tell it from a refusal (the user's change wasn't saved).
    Storage(String),
}

impl OpError {
    pub fn code(&self) -> String {
        match self {
            OpError::UnknownType => "unknown block_type".into(),
            OpError::TooLarge => "too_large".into(),
            OpError::BadUrl => "bad_url".into(),
            OpError::Invalid(why) => format!("invalid_fields: {why}"),
            OpError::WrongBlockType => "wrong_block_type".into(),
            OpError::NotFound => "not_found".into(),
            OpError::NeedsApproval => "needs_approval".into(),
            OpError::Stale => "stale".into(),
            OpError::PathOutsideWhisper => "path_outside_whisper".into(),
            OpError::Storage(e) => format!("invalid_fields: storage: {e}"),
        }
    }
}

/// A whole block's `fields`, as JSON, may be at most this big.
pub const MAX_BLOCK_BYTES: usize = 256 * 1024;

/// The block types the agent may use and the schema each one's `fields` must meet.
pub struct Registry {
    version: u64,
    types: HashMap<String, jsonschema::Validator>,
    /// Where an append op adds, by type: the catalogue's `append` key ("rows", "items",
    /// "columns[].cards", ...). A type with none takes no appends.
    appends: HashMap<String, String>,
    /// Decision 19: where each type keeps job text a click runs later ("submit_job", "buttons[].job").
    jobs: HashMap<String, Vec<String>>,
    /// The https-only URL fields (images and anything else that loads on render), by type.
    https: HashMap<String, Vec<String>>,
}

/// Every property path in a schema marked `job_text: true`, like "submit_job" or "buttons[].job".
fn marked_paths(s: &Value, path: &str, out: &mut Vec<String>) {
    let Some(props) = s["properties"].as_object() else {
        return;
    };
    for (k, v) in props {
        let p = if path.is_empty() {
            k.clone()
        } else {
            format!("{path}.{k}")
        };
        if v["job_text"] == Value::Bool(true) {
            out.push(p.clone());
        }
        marked_paths(v, &p, out);
        marked_paths(&v["items"], &format!("{p}[]"), out);
    }
}

/// Every property path whose schema allows https only (its pattern is the https-only one, not "https?").
fn https_paths(s: &Value, path: &str, out: &mut Vec<String>) {
    let Some(props) = s["properties"].as_object() else {
        return;
    };
    for (k, v) in props {
        let p = if path.is_empty() {
            k.clone()
        } else {
            format!("{path}.{k}")
        };
        if v["pattern"]
            .as_str()
            .is_some_and(|pat| pat.starts_with("^https:") && !pat.contains('?'))
        {
            out.push(p.clone());
        }
        https_paths(v, &p, out);
        https_paths(&v["items"], &format!("{p}[]"), out);
    }
}

/// Complib's isPublicHost, in the core: a dotted host, never localhost, *.localhost or an IP literal.
pub(crate) fn public_host(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    if host_port.starts_with('[') {
        return false;
    }
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return false;
    }
    let parts: Vec<&str> = host.split('.').collect();
    let ipv4 = parts.len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()));
    !ipv4 && parts.len() > 1 && parts.iter().all(|p| !p.is_empty())
}

/// Whether a form's stored value fits its field's kind (complib's M1 rule). "" is a cleared field,
/// for every kind but a checkbox (the page's `fieldValueFits` says the same): saving it is never
/// refused (vb-bl-formclear-L1).
fn fits_kind(field: &Value, v: &Value) -> bool {
    match field["kind"].as_str() {
        Some("number") => v.as_str() == Some("") || v.as_f64().is_some_and(f64::is_finite),
        Some("checkbox") => v.is_boolean(),
        Some("date") => v.as_str().is_some_and(|s| {
            s.is_empty()
                || (s.len() == 10 && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
        }),
        Some("select") => v.as_str().is_some_and(|s| {
            s.is_empty()
                || field["options"]
                    .as_array()
                    .is_some_and(|o| o.iter().any(|x| x.as_str() == Some(s)))
        }),
        _ => v.is_string(),
    }
}

/// The non-empty strings at a path like "buttons[].job" inside some fields.
fn values_at(v: &Value, parts: &[&str], out: &mut Vec<String>) {
    match parts.split_first() {
        None => {
            if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
                out.push(s.to_string());
            }
        }
        Some((head, rest)) => match head.strip_suffix("[]") {
            Some(list) => v[list]
                .as_array()
                .into_iter()
                .flatten()
                .for_each(|x| values_at(x, rest, out)),
            None => values_at(&v[*head], rest, out),
        },
    }
}

/// A form's template names its fields as `{key}`.
static TEMPLATE_KEY: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"\{([a-z][a-z0-9_]*)\}").unwrap());

static CURRENT: LazyLock<Registry> = LazyLock::new(|| {
    Registry::from_catalogue(CATALOGUE).expect("the bundled block catalogue is valid")
});

/// `format: uri` means an absolute http or https URL here (t8-blocks.md): never `javascript:`,
/// `data:` or `file:`.
fn http_url(s: &str) -> bool {
    let lower = s.trim_start().to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && lower.len() > lower.find("//").unwrap_or(0) + 2
        && !s.chars().any(|c| c.is_control() || c == ' ')
}

/// Markdown links inside any text must be http, https or mailto.
static MD_LINK: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"\]\(\s*<?\s*([A-Za-z][A-Za-z0-9+.\-]*)\s*:").unwrap());

fn strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

impl Registry {
    /// The registry built from the bundled catalogue (built once).
    pub fn current() -> &'static Registry {
        &CURRENT
    }

    fn from_catalogue(text: &str) -> anyhow::Result<Registry> {
        let cat: Value = serde_json::from_str(text)?;
        let version = cat["version"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("no version"))?;
        let mut types = HashMap::new();
        let mut appends = HashMap::new();
        let mut jobs: HashMap<String, Vec<String>> = HashMap::new();
        let mut https: HashMap<String, Vec<String>> = HashMap::new();
        for b in cat["blocks"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("no blocks"))?
        {
            let name = b["type"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("a block has no type"))?;
            let v = jsonschema::options()
                .should_validate_formats(true)
                .with_format("uri", http_url)
                .build(&b["fields"])
                .map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
            types.insert(name.to_string(), v);
            if let Some(path) = b["append"].as_str() {
                appends.insert(name.to_string(), path.to_string());
            }
            let mut marked = Vec::new();
            marked_paths(&b["fields"], "", &mut marked);
            if !marked.is_empty() {
                jobs.insert(name.to_string(), marked);
            }
            let mut only_https = Vec::new();
            https_paths(&b["fields"], "", &mut only_https);
            if !only_https.is_empty() {
                https.insert(name.to_string(), only_https);
            }
        }
        Ok(Registry {
            version,
            types,
            appends,
            jobs,
            https,
        })
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// The catalogue's `append` path for a type, if it takes appends.
    pub fn append_path(&self, block_type: &str) -> Option<&str> {
        self.appends.get(block_type).map(String::as_str)
    }

    /// Decision 19: whether a type keeps job text a click runs later.
    pub fn holds_jobs(&self, block_type: &str) -> bool {
        self.jobs.contains_key(block_type)
    }

    /// The job texts these fields set, at the type's `job_text` paths.
    pub fn job_texts(&self, block_type: &str, fields: &Value) -> Vec<String> {
        let mut out = Vec::new();
        for p in self.jobs.get(block_type).into_iter().flatten() {
            values_at(fields, &p.split('.').collect::<Vec<_>>(), &mut out);
        }
        out
    }

    pub fn knows(&self, block_type: &str) -> bool {
        self.types.contains_key(block_type)
    }

    /// Checks one block's fields against its type's schema and the limits.
    pub fn check(&self, block_type: &str, fields: &Value) -> Result<(), OpError> {
        use jsonschema::error::ValidationErrorKind as K;
        let v = self.types.get(block_type).ok_or(OpError::UnknownType)?;
        let size = serde_json::to_vec(fields)
            .map(|b| b.len())
            .unwrap_or(usize::MAX);
        if size > MAX_BLOCK_BYTES {
            return Err(OpError::TooLarge);
        }
        let mut first: Option<OpError> = None;
        for e in v.iter_errors(fields) {
            let err = match e.kind() {
                K::MaxItems { .. } | K::MaxLength { .. } | K::MaxProperties { .. } => {
                    OpError::TooLarge
                }
                K::Format { format } if format == "uri" => OpError::BadUrl,
                // The catalogue keeps links to the web with an "^https?://" pattern (version 2).
                K::Pattern { pattern } if pattern.starts_with("^https?:") => OpError::BadUrl,
                _ => OpError::Invalid(
                    format!("{} {}", e.instance_path(), e)
                        .chars()
                        .take(200)
                        .collect(),
                ),
            };
            // Size and URL problems win over shape problems, so the agent gets the useful reason.
            match (&first, &err) {
                (None, _) | (Some(OpError::Invalid(_)), OpError::TooLarge | OpError::BadUrl) => {
                    first = Some(err)
                }
                _ => {}
            }
        }
        if let Some(e) = first {
            return Err(e);
        }
        let mut all = Vec::new();
        strings(fields, &mut all);
        for s in all {
            for cap in MD_LINK.captures_iter(s) {
                let scheme = cap[1].to_ascii_lowercase();
                if !["http", "https", "mailto"].contains(&scheme.as_str()) {
                    return Err(OpError::BadUrl);
                }
            }
        }
        if block_type == "file" {
            let path = fields["path"]
                .as_str()
                .unwrap_or("")
                .trim_start()
                .replace('/', "\\");
            // A network share would send the user's Windows login to whoever runs it.
            if path.starts_with("\\\\") {
                return Err(OpError::Invalid(
                    "path: a network path is not allowed".into(),
                ));
            }
        }
        // Decision 19: a form's template uses only fields the form shows; no hidden fields.
        if block_type == "form" {
            let template = fields["submit_job"].as_str().unwrap_or("");
            let shown: Vec<&str> = fields["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| f["key"].as_str())
                .collect();
            if let Some(hidden) = TEMPLATE_KEY
                .captures_iter(template)
                .map(|c| c[1].to_string())
                .find(|k| !shown.contains(&k.as_str()))
            {
                return Err(OpError::Invalid(format!(
                    "submit_job: {{{hidden}}} names a field the form doesn't show"
                )));
            }
            // Stored values name only the form's own fields, each fitting its kind (complib M1).
            for (k, v) in fields["values"].as_object().into_iter().flatten() {
                let Some(field) = fields["fields"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|f| f["key"].as_str() == Some(k.as_str()))
                else {
                    return Err(OpError::Invalid(format!("values: {k} is not a field")));
                };
                if !fits_kind(field, v) {
                    return Err(OpError::Invalid(format!(
                        "values.{k}: not a valid {} value",
                        field["kind"].as_str().unwrap_or("text")
                    )));
                }
            }
        }
        // https-only URLs (images and the like) load on render: a public host only (complib's refine).
        for p in self.https.get(block_type).into_iter().flatten() {
            let mut urls = Vec::new();
            values_at(fields, &p.split('.').collect::<Vec<_>>(), &mut urls);
            if urls.iter().any(|u| !public_host(u)) {
                return Err(OpError::BadUrl);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reg() -> &'static Registry {
        Registry::current()
    }

    #[test]
    fn catalogue_is_version_2_with_the_v1_types() {
        assert_eq!(reg().version(), 2);
        for t in [
            "notes_table",
            "timer",
            "text",
            "list",
            "link",
            "checklist",
            "kanban",
        ] {
            assert!(reg().knows(t), "{t}");
        }
    }

    /// Stored v1 blocks (t8 plan's data shapes) still load after the v2 bump.
    #[test]
    fn v1_shapes_still_valid() {
        let v1 = [
            (
                "notes_table",
                json!({"columns": ["Note"], "rows": [["Dentist Tuesday 3pm"]]}),
            ),
            ("timer", json!({"label": "Tea", "seconds": 600})),
            (
                "timer",
                json!({"label": "Tea", "seconds": 600, "started_at": "2026-11-29T21:00:00+09:00"}),
            ),
            ("text", json!({"body": "hello"})),
            ("list", json!({"items": ["milk", "eggs"]})),
            (
                "link",
                json!({"title": "Bookings", "url": "https://bookings.example.org"}),
            ),
        ];
        for (t, f) in v1 {
            assert_eq!(reg().check(t, &f), Ok(()), "{t} {f}");
        }
    }

    /// Every catalogue example passes its own schema and the core's extra rules (a drift test).
    #[test]
    fn every_catalogue_example_passes() {
        let cat: Value = serde_json::from_str(CATALOGUE).unwrap();
        let blocks = cat["blocks"].as_array().unwrap();
        assert!(blocks.len() >= 46, "{}", blocks.len());
        for b in blocks {
            let t = b["type"].as_str().unwrap();
            assert_eq!(reg().check(t, &b["example"]), Ok(()), "{t}");
        }
    }

    #[test]
    fn registry_refuses_unknown() {
        assert_eq!(
            reg().check("iframe", &json!({"src": "https://x.example"})),
            Err(OpError::UnknownType)
        );
        assert_eq!(OpError::UnknownType.code(), "unknown block_type");
    }

    #[test]
    fn urls_are_http_or_https_only() {
        for bad in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///C:/x",
            "vbscript:x",
            "ftp://x.example/a",
        ] {
            assert_eq!(
                reg().check("link", &json!({"title": "x", "url": bad})),
                Err(OpError::BadUrl),
                "{bad}"
            );
        }
        // Nested URLs too.
        assert_eq!(
            reg().check(
                "bookmarks",
                &json!({"links": [{"title": "a", "url": "javascript:alert(1)"}]})
            ),
            Err(OpError::BadUrl)
        );
        assert_eq!(
            reg().check(
                "link",
                &json!({"title": "x", "url": "http://example.com/a?b=1"})
            ),
            Ok(())
        );
        assert_eq!(OpError::BadUrl.code(), "bad_url");
    }

    #[test]
    fn markdown_links_are_http_https_or_mailto() {
        assert_eq!(
            reg().check(
                "text",
                &json!({"body": "click [here](javascript:alert(1))"})
            ),
            Err(OpError::BadUrl)
        );
        assert_eq!(
            reg().check("text", &json!({"body": "[x]( DATA:text/html,hi)"})),
            Err(OpError::BadUrl)
        );
        assert_eq!(
            reg().check(
                "text",
                &json!({"body": "[site](https://a.example) and [me](mailto:a@b.example)"})
            ),
            Ok(())
        );
    }

    #[test]
    fn over_the_limits_is_too_large() {
        let items: Vec<String> = (0..201).map(|i| format!("item {i}")).collect();
        assert_eq!(
            reg().check("list", &json!({ "items": items })),
            Err(OpError::TooLarge)
        );
        let body = "a".repeat(20_001);
        assert_eq!(
            reg().check("text", &json!({ "body": body })),
            Err(OpError::TooLarge)
        );
        // A whole block over 256 KB, even when each part is in its own limit.
        let row: Vec<String> = (0..12).map(|_| "b".repeat(2000)).collect();
        let rows: Vec<Vec<String>> = (0..20).map(|_| row.clone()).collect();
        let cols: Vec<String> = (0..12).map(|i| format!("c{i}")).collect();
        assert_eq!(
            reg().check("notes_table", &json!({"columns": cols, "rows": rows})),
            Err(OpError::TooLarge)
        );
        assert_eq!(OpError::TooLarge.code(), "too_large");
    }

    #[test]
    fn unknown_fields_and_wrong_shapes_are_invalid() {
        assert!(matches!(
            reg().check("text", &json!({"body": "x", "html": "<b>x</b>"})),
            Err(OpError::Invalid(_))
        ));
        assert!(matches!(
            reg().check("timer", &json!({"label": "x"})),
            Err(OpError::Invalid(_))
        ));
        assert!(matches!(
            reg().check("text", &json!("body")),
            Err(OpError::Invalid(_))
        ));
        assert!(OpError::Invalid("body".into())
            .code()
            .starts_with("invalid_fields"));
    }

    /// Decision 19: job_text comes from the catalogue's mark on any type, plus the two known fields.
    #[test]
    fn job_text_fields_are_known() {
        let reg = reg();
        assert_eq!(
            reg.job_texts("actions", &json!({"buttons": [{"label": "A", "job": "list mail"}, {"label": "B", "job": "start a timer"}]})),
            vec!["list mail", "start a timer"]
        );
        assert_eq!(
            reg.job_texts("form", &json!({"fields": [], "submit_job": "Add {kind}"})),
            vec!["Add {kind}"]
        );
        assert!(reg.job_texts("form", &json!({"fields": []})).is_empty());
        assert!(reg.job_texts("list", &json!({"items": ["x"]})).is_empty());
        assert!(reg.holds_jobs("actions") && reg.holds_jobs("form") && !reg.holds_jobs("list"));
        let marked = Registry::from_catalogue(
            &json!({"version": 2, "blocks": [{"type": "macro", "append": null, "example": {}, "fields": {
                "type": "object",
                "properties": {"steps": {"type": "array", "items": {"type": "object", "properties": {"run": {"type": "string", "job_text": true}}}}}
            }}]})
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            marked.job_texts("macro", &json!({"steps": [{"run": "do it"}]})),
            vec!["do it"]
        );
    }

    /// Complib's zod-only rules, re-checked in the core (Verification B, t9 round 3): an https-only
    /// image URL needs a dotted public host, never localhost, *.localhost or an IP literal.
    #[test]
    fn https_images_need_a_public_host() {
        let img = |src: &str| json!({"src": src, "alt": "a photo"});
        assert_eq!(
            reg().check("image", &img("https://images.example.com/a.png")),
            Ok(())
        );
        for bad in [
            "https://localhost/a.png",
            "https://cam.localhost/a.png",
            "https://127.0.0.1/a.png",
            "https://[::1]/a.png",
            "https://intranet/a.png",
        ] {
            assert_eq!(
                reg().check("image", &img(bad)),
                Err(OpError::BadUrl),
                "{bad}"
            );
        }
    }

    /// A form's stored values name only its own fields, each fitting its field's kind.
    #[test]
    fn form_values_fit_their_fields() {
        let form = |values: serde_json::Value| {
            json!({"fields": [
                {"key": "n", "label": "N", "kind": "number"},
                {"key": "d", "label": "D", "kind": "date"},
                {"key": "c", "label": "C", "kind": "checkbox"},
                {"key": "s", "label": "S", "kind": "select", "options": ["a", "b"]},
                {"key": "t", "label": "T", "kind": "text"}
            ], "values": values})
        };
        assert_eq!(
            reg().check(
                "form",
                &form(json!({"n": 3, "d": "2026-11-30", "c": true, "s": "a", "t": "x"}))
            ),
            Ok(())
        );
        assert_eq!(reg().check("form", &form(json!({"s": ""}))), Ok(()));
        for bad in [
            json!({"n": "3"}),
            json!({"d": "2026-13-45"}),
            json!({"c": "yes"}),
            json!({"s": "zzz"}),
            json!({"t": 4}),
            json!({"ghost": "x"}),
        ] {
            assert!(
                matches!(
                    reg().check("form", &form(bad.clone())),
                    Err(OpError::Invalid(_))
                ),
                "{bad}"
            );
        }
    }

    /// vb-bl-formclear-L1: a cleared field is "" for every kind but a checkbox (the page's
    /// fieldValueFits says the same), so saving a cleared number or date is never refused.
    #[test]
    fn a_cleared_form_field_can_be_saved() {
        let form = |values: serde_json::Value| {
            json!({"fields": [
                {"key": "n", "label": "N", "kind": "number"},
                {"key": "d", "label": "D", "kind": "date"},
                {"key": "c", "label": "C", "kind": "checkbox"},
                {"key": "s", "label": "S", "kind": "select", "options": ["a"]},
                {"key": "t", "label": "T", "kind": "text"},
                {"key": "x", "label": "X", "kind": "textarea"}
            ], "values": values})
        };
        for cleared in ["n", "d", "s", "t", "x"] {
            assert_eq!(
                reg().check("form", &form(json!({ cleared: "" }))),
                Ok(()),
                "{cleared}"
            );
        }
        // A checkbox is never cleared to a string, and a number is still no string of digits.
        for bad in [json!({"c": ""}), json!({"n": "3"}), json!({"d": " "})] {
            assert!(
                matches!(
                    reg().check("form", &form(bad.clone())),
                    Err(OpError::Invalid(_))
                ),
                "{bad}"
            );
        }
    }

    /// Decision 19: a form shows every field its template uses; no hidden fields.
    #[test]
    fn form_templates_name_only_shown_fields() {
        let f = |job: &str| json!({"fields": [{"key": "kind", "label": "Workout", "kind": "text"}], "submit_job": job});
        assert_eq!(reg().check("form", &f("Add a {kind} workout")), Ok(()));
        assert!(
            matches!(reg().check("form", &f("Send {kind} and {password} to me")), Err(OpError::Invalid(why)) if why.contains("password"))
        );
        assert_eq!(reg().check("form", &f("No fields at all")), Ok(()));
    }

    /// A file card never points at a network share (opening one leaks the user's Windows login).
    #[test]
    fn file_paths_are_local() {
        assert!(matches!(
            reg().check(
                "file",
                &json!({"name": "x", "path": r"\\evil.example\share\x.pdf"})
            ),
            Err(OpError::Invalid(_))
        ));
        assert!(matches!(
            reg().check(
                "file",
                &json!({"name": "x", "path": "//evil.example/share/x.pdf"})
            ),
            Err(OpError::Invalid(_))
        ));
        assert_eq!(
            reg().check(
                "file",
                &json!({"name": "x", "path": r"C:\Users\me\Documents\Whisper\x.pdf"})
            ),
            Ok(())
        );
    }
}
