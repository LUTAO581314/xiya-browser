//! Structured, sanitized, rotating JSON Lines file logger.
//!
//! Records are written to `<data_dir>/logs/xiya.log` (or `<log_dir>/xiya.log` for a
//! directly constructed [`Logger`]) as one JSON object per line:
//! `{"ts":"...","level":"info|warn|error|debug","module":"...","event":"...","fields":{...}}`.
//! Sensitive field values and free-text secrets are redacted before serialization.
//! Logging is best-effort and must never panic or interrupt the caller.
#![allow(dead_code)]

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};

use serde_json::{json, Map, Value};

/// Default single-file size limit (2 MiB).
const DEFAULT_MAX_BYTES: u64 = 2 * 1024 * 1024;
/// Default retained file count: `xiya.log` plus `xiya.log.1` .. `xiya.log.4`.
const DEFAULT_MAX_FILES: usize = 5;
const LOG_FILE_NAME: &str = "xiya.log";
const REDACTED: &str = "<redacted>";
const MIN_MAX_BYTES: u64 = 128;

const SENSITIVE_HEADER_NAMES: [&str; 3] = ["authorization", "set-cookie", "cookie"];
const AUTH_SCHEMES: [&str; 2] = ["bearer", "basic"];
const WHOLE_REDACT_SCHEMES: [&str; 4] = ["vless", "vmess", "trojan", "ss"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "debug" => Self::Debug,
            "warn" | "warning" => Self::Warn,
            "error" => Self::Error,
            _ => Self::Info,
        }
    }

    fn as_str(self) -> &'static str {
        match self { Self::Debug => "debug", Self::Info => "info", Self::Warn => "warn", Self::Error => "error" }
    }

    fn allows(self, message: Self) -> bool {
        message >= self
    }
}

/// File logger writing sanitized JSON Lines records into `log_dir`.
///
/// `log_dir` is the directory that directly contains `xiya.log`; the global
/// [`init`] helper passes `<data_dir>/logs`.
#[derive(Debug)]
pub struct Logger {
    log_dir: PathBuf,
    log_path: PathBuf,
    level: Level,
    max_bytes: u64,
    max_files: usize,
}

impl Logger {
    /// Creates an isolated logger (not connected to the global logger), intended
    /// for tests and embedders. `max_bytes` is clamped to a small safe minimum
    /// and `max_files` is clamped to at least 1.
    pub fn new(log_dir: &Path, level: &str, max_bytes: u64, max_files: usize) -> Self {
        let max_bytes = max_bytes.max(MIN_MAX_BYTES);
        Self {
            log_dir: log_dir.to_path_buf(),
            log_path: log_dir.join(LOG_FILE_NAME),
            level: Level::parse(level),
            max_bytes,
            max_files: max_files.max(1),
        }
    }

    pub fn set_level(&mut self, level: &str) { self.level = Level::parse(level); }

    pub fn log(&mut self, module: &str, level: &str, event: &str, fields: Value) {
        self.log_level(module, Level::parse(level), event, fields);
    }

    pub fn info(&mut self, module: &str, event: &str, fields: Value) { self.log_level(module, Level::Info, event, fields); }

    pub fn warn(&mut self, module: &str, event: &str, fields: Value) { self.log_level(module, Level::Warn, event, fields); }

    pub fn error(&mut self, module: &str, event: &str, fields: Value) { self.log_level(module, Level::Error, event, fields); }

    pub fn debug(&mut self, module: &str, event: &str, fields: Value) { self.log_level(module, Level::Debug, event, fields); }

    fn log_level(&mut self, module: &str, level: Level, event: &str, fields: Value) {
        if !self.level.allows(level) { return; }
        let line = format_record(level, module, event, fields, self.line_limit());
        if self.write_to_file(&line).is_err() { write_stderr_line(&line); }
    }

    fn line_limit(&self) -> usize { line_limit_for(self.max_bytes) }

    fn write_to_file(&self, line: &str) -> io::Result<()> {
        ensure_log_dir(&self.log_dir)?;
        let record_len = line.len() as u64 + 1;
        let current_size = match fs::metadata(&self.log_path) {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        if current_size > 0 && current_size.saturating_add(record_len) > self.max_bytes {
            self.rotate()?;
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&self.log_path)?;
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        Ok(())
    }

    fn rotate(&self) -> io::Result<()> {
        self.remove_stale_backups()?;
        if self.max_files <= 1 {
            return remove_if_exists(&self.log_path);
        }
        remove_if_exists(&self.backup_path(self.max_files - 1))?;
        for index in (1..self.max_files - 1).rev() {
            rename_if_exists(&self.backup_path(index), &self.backup_path(index + 1))?;
        }
        rename_if_exists(&self.log_path, &self.backup_path(1))
    }

    fn backup_path(&self, index: usize) -> PathBuf {
        self.log_dir.join(format!("{LOG_FILE_NAME}.{index}"))
    }

    /// Removes backups left over from a previous, larger `max_files` setting so
    /// the retained count never exceeds the configured limit.
    fn remove_stale_backups(&self) -> io::Result<()> {
        let entries = fs::read_dir(&self.log_dir)?;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue; };
            let Some(suffix) = name.strip_prefix("xiya.log.") else { continue; };
            let Ok(index) = suffix.parse::<usize>() else { continue; };
            if index >= self.max_files { remove_if_exists(&entry.path())?; }
        }
        Ok(())
    }
}

static GLOBAL_LOGGER: OnceLock<Mutex<Logger>> = OnceLock::new();
static PANIC_HOOK: Once = Once::new();

/// Initializes the process-global logger once. Later calls are ignored.
///
/// The log file is `<data_dir>/logs/xiya.log`. The logs directory and file are
/// created lazily on the first write; on Unix the directory is created with mode
/// `0700` and the file with mode `0600`.
pub fn init(data_dir: &Path, level: &str) {
    let log_dir = data_dir.join("logs");
    let _ = GLOBAL_LOGGER.get_or_init(|| Mutex::new(Logger::new(&log_dir, level, DEFAULT_MAX_BYTES, DEFAULT_MAX_FILES)));
}

/// Alias for [`init`] using the default rotation policy.
pub fn init_default(data_dir: &Path, level: &str) { init(data_dir, level); }

/// Updates the global logger's minimum level. Unknown values fall back to `info`.
/// Calling this before [`init`] is a no-op.
pub fn set_level(level: &str) {
    if let Some(logger) = GLOBAL_LOGGER.get() {
        let mut guard = lock_logger(logger);
        guard.set_level(level);
    }
}

pub fn info(module: &str, event: &str, fields: Value) { log_line(module, "info", event, fields); }

pub fn warn(module: &str, event: &str, fields: Value) { log_line(module, "warn", event, fields); }

pub fn error(module: &str, event: &str, fields: Value) { log_line(module, "error", event, fields); }

pub fn debug(module: &str, event: &str, fields: Value) { log_line(module, "debug", event, fields); }

/// Logs one record through the global logger. `level` is one of
/// `debug|info|warn|error`; unknown values fall back to `info`.
pub fn log_line(module: &str, level: &str, event: &str, fields: Value) {
    dispatch(Level::parse(level), module, event, fields);
}

fn dispatch(level: Level, module: &str, event: &str, fields: Value) {
    match GLOBAL_LOGGER.get() {
        Some(logger) => lock_logger(logger).log_level(module, level, event, fields),
        None => {
            // Without an initialized logger, keep diagnostics visible on stderr
            // instead of silently discarding them (or panicking).
            let line = format_record(level, module, event, fields, line_limit_for(DEFAULT_MAX_BYTES));
            write_stderr_line(&line);
        }
    }
}

fn lock_logger(logger: &Mutex<Logger>) -> MutexGuard<'_, Logger> {
    logger.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Installs a panic hook that logs a sanitized panic payload and source location
/// (`file:line`) through `error("panic", "panic", ...)`. Idempotent; subsequent
/// calls do nothing. The previous hook is intentionally not chained because it
/// would print the unsanitized payload.
pub fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let payload = if let Some(text) = info.payload().downcast_ref::<&str>() {
                (*text).to_string()
            } else if let Some(text) = info.payload().downcast_ref::<String>() {
                text.clone()
            } else {
                "non-string panic payload".to_string()
            };
            let message = redact_text(&payload);
            let (file, line) = match info.location() {
                Some(location) => (location.file(), location.line()),
                None => ("unknown", 0),
            };
            error("panic", "panic", json!({"message": message, "file": file, "line": line}));
        }));
    });
}

fn ensure_log_dir(dir: &Path) -> io::Result<()> {
    match fs::metadata(dir) {
        Ok(metadata) if metadata.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "log directory path exists but is not a directory",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn rename_if_exists(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn write_stderr_line(line: &str) {
    let mut stderr = io::stderr().lock();
    let _ = stderr.write_all(line.as_bytes()).and_then(|()| stderr.write_all(b"\n"));
}

fn line_limit_for(max_bytes: u64) -> usize {
    let max_bytes = max_bytes.max(MIN_MAX_BYTES) as usize;
    if max_bytes >= 1024 { (max_bytes / 4).max(256).min(max_bytes) } else { max_bytes.saturating_sub(1) }
}

fn format_record(level: Level, module: &str, event: &str, fields: Value, line_limit: usize) -> String {
    let ts = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false);
    let mut module = redact_text(module);
    let mut event = redact_text(event);
    let mut fields = sanitize_fields(fields);

    let mut line = serialize_record(&ts, level, &module, &event, &fields);
    if line.len() <= line_limit { return line; }

    let original_bytes = serde_json::to_string(&fields).map_or(0, |serialized| serialized.len() as u64);

    // Shrink string values in the fields before discarding the whole payload.
    let mut string_cap = 64usize;
    loop {
        truncate_value_strings(&mut fields, string_cap);
        line = serialize_record(&ts, level, &module, &event, &fields);
        if line.len() <= line_limit { return line; }
        if string_cap == 0 { break; }
        string_cap /= 2;
    }

    // Many keys or very large non-string structures: replace fields with a marker.
    fields = json!({"truncated": true, "original_bytes": original_bytes});
    line = serialize_record(&ts, level, &module, &event, &fields);
    if line.len() <= line_limit { return line; }

    fields = json!({"truncated": true});
    line = serialize_record(&ts, level, &module, &event, &fields);
    if line.len() <= line_limit { return line; }

    // Finally shrink the envelope strings if they alone exceed the limit.
    let mut envelope_cap = 64usize;
    loop {
        truncate_str(&mut module, envelope_cap);
        truncate_str(&mut event, envelope_cap);
        line = serialize_record(&ts, level, &module, &event, &fields);
        if line.len() <= line_limit { return line; }
        if envelope_cap == 0 { break; }
        envelope_cap /= 2;
    }

    // `line_limit` is clamped so this should be unreachable in practice; keep the
    // hard byte bound anyway without splitting a UTF-8 code point.
    if line.len() > line_limit {
        let mut cut = line_limit;
        while cut > 0 && !line.is_char_boundary(cut) { cut -= 1; }
        line.truncate(cut);
    }
    line
}

fn serialize_record(ts: &str, level: Level, module: &str, event: &str, fields: &Value) -> String {
    let mut record = Map::new();
    record.insert("ts".to_string(), Value::String(ts.to_string()));
    record.insert("level".to_string(), Value::String(level.as_str().to_string()));
    record.insert("module".to_string(), Value::String(module.to_string()));
    record.insert("event".to_string(), Value::String(event.to_string()));
    record.insert("fields".to_string(), fields.clone());
    match serde_json::to_string(&Value::Object(record)) {
        Ok(line) => line,
        Err(_) => format!(
            "{{\"ts\":\"{}\",\"level\":\"{}\",\"module\":\"logging\",\"event\":\"serialization_error\",\"fields\":{{}}}}",
            ts,
            level.as_str()
        ),
    }
}

fn truncate_str(value: &mut String, max_bytes: usize) {
    if value.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value.truncate(end);
}

fn truncate_value_strings(value: &mut Value, max_bytes: usize) {
    match value {
        Value::String(text) => {
            if text.as_str() != REDACTED {
                truncate_str(text, max_bytes);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| truncate_value_strings(item, max_bytes)),
        Value::Object(map) => map.values_mut().for_each(|value| truncate_value_strings(value, max_bytes)),
        _ => {}
    }
}

fn sanitize_fields(fields: Value) -> Value {
    match sanitize_value(fields) {
        Value::Object(map) => Value::Object(map),
        Value::Null => Value::Object(Map::new()),
        other => {
            let mut wrapper = Map::new();
            wrapper.insert("value".to_string(), other);
            Value::Object(wrapper)
        }
    }
}

fn sanitize_value(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sanitized = Map::new();
            for (key, value) in map {
                let safe_value = if is_sensitive_field_key(&key) {
                    Value::String(REDACTED.to_string())
                } else {
                    sanitize_value(value)
                };
                sanitized.insert(key, safe_value);
            }
            Value::Object(sanitized)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sanitize_value).collect()),
        Value::String(text) => Value::String(redact_text(&text)),
        other => other,
    }
}

fn is_sensitive_field_key(key: &str) -> bool {
    let words = split_key_words(key);
    for word in &words {
        let singular = word.strip_suffix('s').unwrap_or(word.as_str());
        if matches!(
            singular,
            "token" | "secret" | "password" | "passwd" | "pwd" | "cookie" | "authorization"
                | "uuid" | "key" | "uri" | "url" | "pbk" | "sid" | "credential"
        ) {
            return true;
        }
    }
    let normalized: String = key
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    matches!(
        normalized.as_str(),
        "proxyurl" | "privatekey" | "publickey" | "shortid" | "apikey" | "accesskey"
            | "secretkey" | "accesstoken" | "refreshtoken" | "idtoken" | "authtoken"
            | "csrftoken" | "sessionid" | "sessiontoken"
    )
}

fn split_key_words(key: &str) -> Vec<String> {
    let chars: Vec<char> = key.chars().collect();
    let mut words = Vec::new();
    let mut current = String::new();
    for (index, &ch) in chars.iter().enumerate() {
        if !ch.is_ascii_alphanumeric() {
            if !current.is_empty() { words.push(std::mem::take(&mut current)); }
            continue;
        }
        if ch.is_ascii_uppercase() && !current.is_empty() {
            let previous = chars[index - 1];
            let next_is_lower = chars.get(index + 1).is_some_and(|next| next.is_ascii_lowercase());
            if previous.is_ascii_lowercase() || previous.is_ascii_digit() || next_is_lower {
                words.push(std::mem::take(&mut current));
            }
        }
        current.push(ch.to_ascii_lowercase());
    }
    if !current.is_empty() { words.push(current); }
    words
}

/// Masks credentials and common secret patterns in free-form text.
pub fn redact_text(input: &str) -> String {
    if input.is_empty() { return String::new(); }
    let headers = redact_headers(input);
    let uris = redact_uris(&headers);
    let schemes = redact_auth_schemes(&uris);
    redact_param_values(&schemes)
}

fn starts_with_ignore_ascii_case(chars: &[char], start: usize, word: &str) -> bool {
    let expected_chars: Vec<char> = word.chars().collect();
    if start + expected_chars.len() > chars.len() { return false; }
    expected_chars
        .iter()
        .enumerate()
        .all(|(offset, expected)| chars[start + offset].eq_ignore_ascii_case(expected))
}

fn is_word_boundary_before(chars: &[char], index: usize) -> bool {
    if index == 0 { return true; }
    let previous = chars[index - 1];
    !(previous.is_ascii_alphanumeric() || previous == '_' || previous == '-')
}

fn redact_headers(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        if let Some(value_start) = header_value_start(&chars, i) {
            if value_start >= len || chars[value_start] == '\n' || chars[value_start] == '\r' {
                out.extend(&chars[i..value_start.min(len)]);
                i = value_start.min(len);
                continue;
            }
            let quote = chars[value_start];
            if quote == '"' || quote == '\'' {
                out.extend(&chars[i..=value_start]);
                out.push_str(REDACTED);
                i = quoted_value_end(&chars, value_start);
                continue;
            }
            out.extend(&chars[i..value_start]);
            out.push_str(REDACTED);
            let mut end = value_start;
            while end < len && chars[end] != '\n' && chars[end] != '\r' {
                end += 1;
            }
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn header_value_start(chars: &[char], start: usize) -> Option<usize> {
    if !is_word_boundary_before(chars, start) {
        return None;
    }
    for name in SENSITIVE_HEADER_NAMES {
        if !starts_with_ignore_ascii_case(chars, start, name) {
            continue;
        }
        let after_name = start + name.len();
        if after_name < chars.len() {
            let next = chars[after_name];
            if next.is_ascii_alphanumeric() || next == '_' || next == '-' {
                continue;
            }
        }
        let mut cursor = after_name;
        while cursor < chars.len() && (chars[cursor] == ' ' || chars[cursor] == '\t') {
            cursor += 1;
        }
        if cursor < chars.len() && (chars[cursor] == '"' || chars[cursor] == '\'') {
            cursor += 1;
            while cursor < chars.len() && (chars[cursor] == ' ' || chars[cursor] == '\t') {
                cursor += 1;
            }
        }
        if cursor < chars.len() && chars[cursor] == ':' {
            cursor += 1;
            while cursor < chars.len() && (chars[cursor] == ' ' || chars[cursor] == '\t') {
                cursor += 1;
            }
            return Some(cursor);
        }
    }
    None
}

fn redact_uris(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        let at_boundary = i == 0 || !(chars[i - 1].is_ascii_alphanumeric() || matches!(chars[i - 1], '+' | '.' | '-'));
        if chars[i].is_ascii_alphabetic() && at_boundary {
            let mut scheme_end = i + 1;
            while scheme_end < len && (chars[scheme_end].is_ascii_alphanumeric() || matches!(chars[scheme_end], '+' | '.' | '-')) {
                scheme_end += 1;
            }
            if scheme_end + 2 < len && chars[scheme_end] == ':' && chars[scheme_end + 1] == '/' && chars[scheme_end + 2] == '/' {
                let authority_start = scheme_end + 3;
                let scheme: String = chars[i..scheme_end].iter().collect();
                let scheme_lower = scheme.to_ascii_lowercase();
                out.extend(&chars[i..authority_start]);
                if WHOLE_REDACT_SCHEMES.contains(&scheme_lower.as_str()) {
                    let mut end = authority_start;
                    while end < len && !is_uri_terminator(chars[end]) {
                        end += 1;
                    }
                    if end == authority_start {
                        let placeholder: Vec<char> = REDACTED.chars().collect();
                        if chars[authority_start..].starts_with(&placeholder) {
                            out.extend(&chars[authority_start..authority_start + placeholder.len()]);
                            i = authority_start + placeholder.len();
                        } else {
                            out.push_str(REDACTED);
                            i = authority_start;
                        }
                    } else {
                        out.push_str(REDACTED);
                        i = end;
                    }
                    continue;
                }
                let mut authority_end = authority_start;
                while authority_end < len && !is_authority_terminator(chars[authority_end]) {
                    authority_end += 1;
                }
                if let Some(at) = (authority_start..authority_end).rev().find(|&index| chars[index] == '@') {
                    out.push_str(REDACTED);
                    out.push('@');
                    i = at + 1;
                } else {
                    i = authority_start;
                }
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn is_uri_terminator(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '"' | '\'' | '`' | '<' | '>' | ')' | ']' | '}' | ',' | ';')
}

fn is_authority_terminator(ch: char) -> bool {
    is_uri_terminator(ch) || matches!(ch, '/' | '?' | '#')
}

fn redact_auth_schemes(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        if let Some(token_start) = auth_token_start(&chars, i) {
            out.extend(&chars[i..token_start]);
            out.push_str(REDACTED);
            let mut end = token_start;
            while end < len && !is_auth_token_terminator(chars[end]) {
                end += 1;
            }
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn auth_token_start(chars: &[char], start: usize) -> Option<usize> {
    if !is_word_boundary_before(chars, start) {
        return None;
    }
    for scheme in AUTH_SCHEMES {
        if !starts_with_ignore_ascii_case(chars, start, scheme) {
            continue;
        }
        let after_scheme = start + scheme.len();
        if after_scheme >= chars.len() {
            continue;
        }
        let next = chars[after_scheme];
        if next.is_ascii_alphanumeric() || next == '_' || next == '-' || !next.is_whitespace() {
            continue;
        }
        let mut token_start = after_scheme;
        while token_start < chars.len() && (chars[token_start] == ' ' || chars[token_start] == '\t') {
            token_start += 1;
        }
        // If the value is already `<redacted>` or empty, do not touch it again.
        if token_start < chars.len() && !is_auth_token_terminator(chars[token_start]) {
            return Some(token_start);
        }
    }
    None
}

fn is_auth_token_terminator(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '"' | '\'' | '`' | '<' | '>' | ',' | ';' | ')' | ']' | '}' | '&')
}

fn redact_param_values(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < len {
        let ch = chars[i];
        if !is_key_char(ch) || (i > 0 && is_key_char(chars[i - 1])) {
            out.push(ch);
            i += 1;
            continue;
        }
        let mut key_end = i;
        while key_end < len && is_key_char(chars[key_end]) {
            key_end += 1;
        }
        let key: String = chars[i..key_end].iter().collect();
        let mut cursor = key_end;
        while cursor < len && (chars[cursor] == ' ' || chars[cursor] == '\t') {
            cursor += 1;
        }
        if cursor >= len || chars[cursor] != '=' {
            out.extend(&chars[i..key_end]);
            i = key_end;
            continue;
        }
        let mut value_start = cursor + 1;
        while value_start < len && (chars[value_start] == ' ' || chars[value_start] == '\t') {
            value_start += 1;
        }
        if !is_sensitive_param_key(&key) || value_start >= len {
            out.extend(&chars[i..value_start]);
            i = value_start;
            continue;
        }
        let first_value = chars[value_start];
        if first_value == '"' || first_value == '\'' {
            out.extend(&chars[i..=value_start]);
            out.push_str(REDACTED);
            i = quoted_value_end(&chars, value_start);
            continue;
        }
        if is_param_value_terminator(first_value) {
            out.extend(&chars[i..value_start]);
            i = value_start;
            continue;
        }
        out.extend(&chars[i..value_start]);
        out.push_str(REDACTED);
        let mut end = value_start;
        while end < len && !is_param_value_terminator(chars[end]) {
            end += 1;
        }
        i = end;
    }
    out
}

fn is_key_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')
}

fn is_param_value_terminator(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '&' | '#' | '"' | '\'' | '`' | '<' | '>' | ')' | ']' | '}' | ',' | ';')
}

/// Returns the index of the closing quote for a quoted value, or the index of the
/// first newline/end when the quote is not closed.
fn quoted_value_end(chars: &[char], open: usize) -> usize {
    let quote = chars[open];
    let mut end = open + 1;
    let mut escaped = false;
    while end < chars.len() {
        let c = chars[end];
        if escaped {
            escaped = false;
            end += 1;
            continue;
        }
        if c == '\\' {
            escaped = true;
            end += 1;
            continue;
        }
        if c == quote || c == '\n' || c == '\r' {
            return end;
        }
        end += 1;
    }
    end
}

fn is_sensitive_param_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    param_key_matches(&lower) || lower.strip_suffix('s').is_some_and(param_key_matches)
}

fn param_key_matches(lower: &str) -> bool {
    if matches!(
        lower,
        "token" | "password" | "passwd" | "pwd" | "secret" | "key" | "api_key" | "apikey"
            | "uuid" | "pbk" | "sid" | "private_key" | "public_key" | "access_token"
            | "refresh_token" | "id_token" | "auth_token" | "session_token" | "csrf_token"
    ) {
        return true;
    }
    (lower.len() > 5 && lower.ends_with("token"))
        || (lower.len() > 6 && lower.ends_with("secret"))
        || (lower.len() > 8 && lower.ends_with("password"))
        || (lower.len() > 6 && lower.ends_with("passwd"))
        || (lower.len() > 4 && lower.ends_with("uuid"))
        || lower.ends_with("_key")
        || lower.ends_with("-key")
        || lower.ends_with(".key")
        || lower.ends_with("_pwd")
        || lower.ends_with("-pwd")
        || lower.ends_with("_sid")
        || lower.ends_with("-sid")
        || lower.ends_with("_pbk")
        || lower.ends_with("-pbk")
        || (lower.len() > 6 && lower.ends_with("apikey"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn temp_log_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "xiya-logging-test-{label}-{}",
            uuid::Uuid::new_v4()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn parse_lines(content: &str) -> Vec<Value> {
        content
            .lines()
            .map(|line| serde_json::from_str(line).expect("log line must be valid JSON"))
            .collect()
    }

    fn read_current_values(log_dir: &Path) -> Vec<Value> {
        match fs::read_to_string(log_dir.join(LOG_FILE_NAME)) {
            Ok(content) => parse_lines(&content),
            Err(_) => Vec::new(),
        }
    }

    fn event_names(values: &[Value]) -> Vec<String> {
        values.iter().map(|value| value["event"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn level_filtering_and_unknown_level_fallback() {
        let dir = temp_log_dir("level-info");
        let mut logger = Logger::new(&dir, "info", 4096, 3);
        logger.debug("m", "debug", json!({}));
        logger.info("m", "info", json!({}));
        logger.warn("m", "warn", json!({}));
        logger.error("m", "error", json!({}));
        assert_eq!(event_names(&read_current_values(&dir)), vec!["info", "warn", "error"]);
        let _ = fs::remove_dir_all(&dir);

        let unknown_dir = temp_log_dir("level-unknown");
        let mut unknown = Logger::new(&unknown_dir, "not-a-level", 4096, 3);
        unknown.debug("m", "debug", json!({}));
        unknown.info("m", "info", json!({}));
        let values = read_current_values(&unknown_dir);
        assert_eq!(values.len(), 1);
        assert_eq!(values[0]["event"], "info");
        let _ = fs::remove_dir_all(&unknown_dir);

        let debug_dir = temp_log_dir("level-debug");
        let mut debug_logger = Logger::new(&debug_dir, "debug", 4096, 3);
        debug_logger.debug("m", "debug", json!({}));
        debug_logger.set_level("error");
        debug_logger.warn("m", "warn", json!({}));
        debug_logger.error("m", "error", json!({}));
        debug_logger.log("m", "warn", "warn-after-error", json!({}));
        assert_eq!(event_names(&read_current_values(&debug_dir)), vec!["debug", "error"]);
        let _ = fs::remove_dir_all(&debug_dir);
    }

    #[test]
    fn structured_line_has_expected_json_shape() {
        let dir = temp_log_dir("shape");
        let mut logger = Logger::new(&dir, "debug", 4096, 3);
        logger.info("relay", "started", json!({"count": 2, "enabled": true}));
        let content = fs::read_to_string(dir.join(LOG_FILE_NAME)).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 1);
        let value: Value = serde_json::from_str(lines[0]).unwrap();
        let object = value.as_object().unwrap();
        assert_eq!(object.len(), 5);
        let ts = value["ts"].as_str().unwrap();
        assert!(chrono::DateTime::parse_from_rfc3339(ts).is_ok());
        assert_eq!(value["level"], "info");
        assert_eq!(value["module"], "relay");
        assert_eq!(value["event"], "started");
        assert_eq!(value["fields"], json!({"count": 2, "enabled": true}));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitizes_sensitive_fields_recursively() {
        let dir = temp_log_dir("fields");
        let mut logger = Logger::new(&dir, "info", 8192, 3);
        logger.info(
            "relay",
            "connected",
            json!({
                "profileName": "Work",
                "token": "MARKER-TOKEN-1",
                "nested": {
                    "Password": "MARKER-PASSWORD-2",
                    "proxyUrl": "socks5://MARKER-USER:MARKER-PASS-3@host:1080",
                    "pbk": "MARKER-PBK-4",
                    "short_id": "MARKER-SHORTID-5",
                    "api_key": "MARKER-APIKEY-6",
                    "authorization": "Bearer MARKER-AUTH-7",
                    "cookie": "session=MARKER-COOKIE-8",
                    "private_key": "MARKER-PRIV-9",
                    "public_key": "MARKER-PUB-10",
                    "uuid": "123e4567-e89b-12d3-a456-426614174000",
                    "key": "MARKER-KEY-11",
                    "uri": "vless://MARKER-URI-12@host:443",
                    "counter": 7,
                    "items": [
                        {"secret": "MARKER-ARR-13"},
                        {"safe": "Bearer MARKER-INLINE-14"}
                    ]
                },
                "message": "request failed with password=MARKER-TEXT-15 and https://u:MARKER-URLPASS-16@host/x"
            }),
        );
        let raw = fs::read_to_string(dir.join(LOG_FILE_NAME)).unwrap();
        let values = parse_lines(&raw);
        assert_eq!(values.len(), 1);
        let fields = &values[0]["fields"];
        assert_eq!(fields["profileName"], "Work");
        assert_eq!(fields["token"], REDACTED);
        assert_eq!(fields["nested"]["Password"], REDACTED);
        assert_eq!(fields["nested"]["proxyUrl"], REDACTED);
        assert_eq!(fields["nested"]["pbk"], REDACTED);
        assert_eq!(fields["nested"]["short_id"], REDACTED);
        assert_eq!(fields["nested"]["api_key"], REDACTED);
        assert_eq!(fields["nested"]["authorization"], REDACTED);
        assert_eq!(fields["nested"]["cookie"], REDACTED);
        assert_eq!(fields["nested"]["private_key"], REDACTED);
        assert_eq!(fields["nested"]["public_key"], REDACTED);
        assert_eq!(fields["nested"]["uuid"], REDACTED);
        assert_eq!(fields["nested"]["key"], REDACTED);
        assert_eq!(fields["nested"]["uri"], REDACTED);
        assert_eq!(fields["nested"]["counter"], 7);
        assert_eq!(fields["nested"]["items"][0]["secret"], REDACTED);
        assert_eq!(fields["nested"]["items"][1]["safe"], "Bearer <redacted>");
        assert_eq!(fields["message"], "request failed with password=<redacted> and https://<redacted>@host/x");
        for marker in [
            "MARKER-TOKEN-1", "MARKER-PASSWORD-2", "MARKER-PASS-3", "MARKER-PBK-4",
            "MARKER-SHORTID-5", "MARKER-APIKEY-6", "MARKER-AUTH-7", "MARKER-COOKIE-8",
            "MARKER-PRIV-9", "MARKER-PUB-10", "MARKER-KEY-11", "MARKER-URI-12",
            "MARKER-ARR-13", "MARKER-INLINE-14", "MARKER-TEXT-15", "MARKER-URLPASS-16",
            "123e4567-e89b-12d3-a456-426614174000",
        ] {
            assert!(!raw.contains(marker), "secret leaked: {marker}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn redact_text_masks_secrets_and_preserves_harmless_text() {
        let text = concat!(
            "GET https://example.com/api?token=abc123&user=bob&password=p%40ss&api_key=k999",
            "&uuid=123e4567-e89b-12d3-a456-426614174000&pbk=PUBKEY123&sid=SID456 HTTP/1.1\n",
            "Authorization: Bearer eyJhbGciOi.payload.sig\n",
            "Cookie: session=COOKIESECRET; theme=dark\n",
            "Set-Cookie: sid=SETCOOKIESECRET; HttpOnly\n",
            "Proxy: socks5://alice:hunter2@1.2.3.4:1080\n",
            "Node: vless://11111111-2222-3333-4444-555555555555@example.com:443?security=reality&pbk=PUBKEY123&sid=SID456#tag\n",
            "Web: http://bob:pw123@example.org/path\n",
            "Form: username=bob&password=formsecret&secret=s3&key=kv&access_token=at123&passwd=pp&pwd=pp2\n",
            "Retry with Bearer standalone.jwt.token and Basic dXNlcjpwYXNz",
        );
        let masked = redact_text(text);
        for secret in [
            "abc123", "p%40ss", "k999", "123e4567-e89b-12d3-a456-426614174000", "PUBKEY123",
            "SID456", "eyJhbGciOi", "COOKIESECRET", "SETCOOKIESECRET", "alice:hunter2",
            "11111111-2222-3333-4444-555555555555", "example.com:443", "bob:pw123",
            "formsecret", "at123", "dXNlcjpwYXNz",
        ] {
            assert!(!masked.contains(secret), "secret leaked: {secret} in {masked}");
        }
        assert!(masked.contains("user=bob"));
        assert!(masked.contains("username=bob"));
        assert!(masked.contains("token=<redacted>"));
        assert!(masked.contains("password=<redacted>"));
        assert!(masked.contains("api_key=<redacted>"));
        assert!(masked.contains("uuid=<redacted>"));
        assert!(masked.contains("pbk=<redacted>"));
        assert!(masked.contains("sid=<redacted>"));
        assert!(masked.contains("Authorization: <redacted>"));
        assert!(masked.contains("Cookie: <redacted>"));
        assert!(masked.contains("Set-Cookie: <redacted>"));
        assert!(masked.contains("socks5://<redacted>@1.2.3.4:1080"));
        assert!(masked.contains("vless://<redacted>"));
        assert!(masked.contains("http://<redacted>@example.org/path"));
        assert!(masked.contains("Bearer <redacted>"));
        assert!(masked.contains("Basic <redacted>"));
        // Redaction is idempotent.
        assert_eq!(redact_text(&masked), masked);

        let harmless = "The key to the keyboard is on the monkey; status=ok, request 123e4567-e89b-12d3-a456-426614174000. See https://example.com/docs?lang=zh and https://example.com/@handle";
        assert_eq!(redact_text(harmless), harmless);
    }

    #[test]
    fn rotates_files_and_keeps_recent_records() {
        let dir = temp_log_dir("rotate");
        let max_bytes = 300u64;
        let max_files = 3usize;
        let mut logger = Logger::new(&dir, "info", max_bytes, max_files);
        for index in 0..20 {
            logger.info("rotate", "tick", json!({"index": index}));
        }
        for (name, expected) in
            [("xiya.log", true), ("xiya.log.1", true), ("xiya.log.2", true), ("xiya.log.3", false)]
        {
            assert_eq!(dir.join(name).exists(), expected, "{name} existence");
        }
        for name in ["xiya.log", "xiya.log.1", "xiya.log.2"] {
            let path = dir.join(name);
            let metadata = fs::metadata(&path).unwrap();
            assert!(metadata.len() <= max_bytes, "{name} size {} exceeds {max_bytes}", metadata.len());
            let content = fs::read_to_string(&path).unwrap();
            assert!(!content.is_empty());
            for value in parse_lines(&content) {
                assert_eq!(value["module"], "rotate");
                assert_eq!(value["event"], "tick");
            }
        }
        let current = parse_lines(&fs::read_to_string(dir.join("xiya.log")).unwrap());
        assert_eq!(current.last().unwrap()["fields"]["index"], 19);

        let mut indexes: Vec<i64> = Vec::new();
        for name in ["xiya.log.2", "xiya.log.1", "xiya.log"] {
            let content = fs::read_to_string(dir.join(name)).unwrap();
            for value in parse_lines(&content) {
                indexes.push(value["fields"]["index"].as_i64().unwrap());
            }
        }
        assert!(indexes.windows(2).all(|pair| pair[1] == pair[0] + 1));
        assert_eq!(*indexes.last().unwrap(), 19);
        assert!(indexes.len() >= 3);
        assert!(!indexes.contains(&0));
        let _ = fs::remove_dir_all(&dir);

        // Tight threshold: one record per file, max_files=2 retains only the newest two.
        let tight_dir = temp_log_dir("rotate-tight");
        let mut tight = Logger::new(&tight_dir, "info", 200, 2);
        for index in 0..5 {
            tight.info("rotate", "tick", json!({"index": index}));
        }
        assert!(!tight_dir.join("xiya.log.2").exists());
        assert!(fs::metadata(tight_dir.join("xiya.log")).unwrap().len() <= 200);
        assert!(fs::metadata(tight_dir.join("xiya.log.1")).unwrap().len() <= 200);
        let current = parse_lines(&fs::read_to_string(tight_dir.join("xiya.log")).unwrap());
        assert_eq!(current.last().unwrap()["fields"]["index"], 4);
        let backup = parse_lines(&fs::read_to_string(tight_dir.join("xiya.log.1")).unwrap());
        assert_eq!(backup.last().unwrap()["fields"]["index"], 3);
        let _ = fs::remove_dir_all(&tight_dir);
    }

    #[test]
    fn oversized_line_is_bounded_and_still_valid_json() {
        let dir = temp_log_dir("oversized");
        let max_bytes = 1024u64;
        let line_limit = 256usize;
        let mut logger = Logger::new(&dir, "debug", max_bytes, 3);
        let big_payload = format!("Bearer OVERSIZE-SECRET-TOKEN {}", "秘密".repeat(2000));
        logger.warn("bulk", "huge", json!({"payload": big_payload, "ok": true}));
        let mut many_fields = Map::new();
        for index in 0..200 {
            many_fields.insert(format!("field_{index}"), json!("value"));
        }
        logger.error("bulk", "many_fields", Value::Object(many_fields));

        let raw = fs::read_to_string(dir.join(LOG_FILE_NAME)).unwrap();
        assert!(raw.len() as u64 <= max_bytes);
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 2);
        for line in &lines {
            assert!(line.len() <= line_limit, "line length {} > {line_limit}", line.len());
        }
        let values = parse_lines(&raw);
        assert_eq!(values[0]["level"], "warn");
        assert_eq!(values[0]["module"], "bulk");
        assert_eq!(values[0]["event"], "huge");
        assert_eq!(values[0]["fields"]["ok"], true);
        let payload = values[0]["fields"]["payload"].as_str().unwrap();
        assert!(payload.len() < 200);
        assert!(payload.contains("<redacted>"));
        assert!(!raw.contains("OVERSIZE-SECRET-TOKEN"));
        assert!(!raw.contains(&"秘密".repeat(100)));

        assert_eq!(values[1]["level"], "error");
        assert_eq!(values[1]["module"], "bulk");
        assert_eq!(values[1]["event"], "many_fields");
        assert_eq!(values[1]["fields"]["truncated"], true);
        assert!(values[1]["fields"]["original_bytes"].as_u64().unwrap() > 1000);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_writes_do_not_panic_and_keep_json_valid() {
        let dir = temp_log_dir("concurrent");
        let logger = Arc::new(Mutex::new(Logger::new(&dir, "info", 1024 * 1024, 5)));
        let mut handles = Vec::new();
        for thread in 0..8 {
            let logger = Arc::clone(&logger);
            handles.push(std::thread::spawn(move || {
                for index in 0..50 {
                    let mut guard = logger.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard.info("concurrent", "tick", json!({"thread": thread, "index": index}));
                }
            }));
        }
        for handle in handles {
            assert!(handle.join().is_ok(), "writer thread panicked");
        }
        let values = read_current_values(&dir);
        assert_eq!(values.len(), 400);
        for value in &values {
            assert_eq!(value["module"], "concurrent");
            assert_eq!(value["event"], "tick");
            assert!(value["fields"]["thread"].as_u64().is_some());
            assert!(value["fields"]["index"].as_u64().is_some());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_errors_fall_back_without_panicking() {
        let base = temp_log_dir("write-error");
        fs::create_dir_all(&base).unwrap();
        let blocker = base.join("not-a-directory");
        fs::write(&blocker, b"x").unwrap();
        let mut logger = Logger::new(&blocker, "info", 256, 3);
        logger.error("fault", "disk_error", json!({"token": "SHOULD-NOT-PANIC"}));
        assert!(blocker.is_file());
        assert_eq!(fs::read(&blocker).unwrap(), b"x");
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn unix_permissions_are_restricted() {
        use std::os::unix::fs::PermissionsExt;

        let base = temp_log_dir("permissions");
        let log_dir = base.join("logs");
        let mut logger = Logger::new(&log_dir, "info", 4096, 3);
        logger.info("perm", "check", json!({}));
        assert_eq!(fs::metadata(&log_dir).unwrap().permissions().mode() & 0o777, 0o700);
        let file_mode = fs::metadata(log_dir.join(LOG_FILE_NAME)).unwrap().permissions().mode();
        assert_eq!(file_mode & 0o777, 0o600);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn global_logger_and_panic_hook() {
        let data_dir = temp_log_dir("global");
        init(&data_dir, "info");
        init_default(&data_dir, "debug"); // second init must be ignored

        info("global", "info_event", json!({"profileName": "Work", "token": "GLOBAL-TOKEN-1"}));
        debug("global", "debug_filtered", json!({}));
        log_line("global", "debug", "debug_filtered_line", json!({}));
        log_line("global", "warn", "warn_event", json!({}));
        log_line("global", "unknown-level", "unknown_level_event", json!({}));
        set_level("debug");
        debug("global", "debug_event", json!({"value": 1}));

        let previous_hook = std::panic::take_hook();
        install_panic_hook();
        install_panic_hook();
        let panicked = std::panic::catch_unwind(|| {
            panic!("boom Bearer PANIC-TOKEN-123 password=PANIC-PASSWORD-456");
        });
        let _ = std::panic::take_hook();
        std::panic::set_hook(previous_hook);
        assert!(panicked.is_err());

        let log_path = data_dir.join("logs").join(LOG_FILE_NAME);
        let content = fs::read_to_string(&log_path).unwrap();
        let values = parse_lines(&content);
        assert_eq!(
            event_names(&values),
            vec!["info_event", "warn_event", "unknown_level_event", "debug_event", "panic"]
        );
        assert_eq!(values[0]["level"], "info");
        assert_eq!(values[0]["fields"]["token"], REDACTED);
        assert_eq!(values[1]["level"], "warn");
        assert_eq!(values[2]["level"], "info");
        assert_eq!(values[3]["level"], "debug");
        assert_eq!(values[3]["fields"]["value"], 1);

        let panic_record = &values[4];
        assert_eq!(panic_record["level"], "error");
        assert_eq!(panic_record["module"], "panic");
        assert_eq!(panic_record["event"], "panic");
        let message = panic_record["fields"]["message"].as_str().unwrap();
        assert!(message.contains("boom"));
        assert!(message.contains("<redacted>"));
        assert!(!message.contains("PANIC-TOKEN-123"));
        assert!(!message.contains("PANIC-PASSWORD-456"));
        assert!(panic_record["fields"]["file"].as_str().unwrap().ends_with("logging.rs"));
        assert!(panic_record["fields"]["line"].as_u64().unwrap() > 0);
        let _ = fs::remove_dir_all(&data_dir);
    }
}
