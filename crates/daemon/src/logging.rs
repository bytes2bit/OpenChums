//! Structured logging (SPEC §15.3): one JSON object per line, every string redacted (INV-05).
use crate::config::LogLevel;
use openchums_protocol::Clock;
use serde_json::{Map, Value, json};
use std::{
    io::Write,
    sync::{Arc, Mutex},
};

pub struct Logger {
    level: LogLevel,
    clock: Arc<dyn Clock>,
    sink: Mutex<Box<dyn Write + Send>>,
}

fn redact_value(v: &mut Value) {
    match v {
        Value::String(s) => *s = openchums_util::redact(s),
        Value::Array(items) => items.iter_mut().for_each(redact_value),
        Value::Object(map) => map.values_mut().for_each(redact_value),
        _ => {}
    }
}

impl Logger {
    pub fn new(level: LogLevel, clock: Arc<dyn Clock>, sink: Box<dyn Write + Send>) -> Self {
        Self {
            level,
            clock,
            sink: Mutex::new(sink),
        }
    }

    pub fn stderr(level: LogLevel, clock: Arc<dyn Clock>) -> Self {
        Self::new(level, clock, Box::new(std::io::stderr()))
    }

    pub fn level(&self) -> LogLevel {
        self.level
    }

    /// Write `{"at", "level", "event", ...fields}` when `level` is enabled. Every string value is redacted,
    /// then the whole line is redacted again, so a registered secret never reaches the log.
    pub fn log(&self, level: LogLevel, event: &str, fields: Value) {
        if level > self.level {
            return;
        }
        let at = jiff::Timestamp::from_millisecond(self.clock.now().get())
            .map(|t| t.to_string())
            .unwrap_or_default();
        let mut line = Map::new();
        line.insert("at".into(), json!(at));
        line.insert("level".into(), json!(level.name()));
        line.insert("event".into(), json!(event));
        if let Value::Object(f) = fields {
            for (k, v) in f {
                if !line.contains_key(&k) {
                    line.insert(k, v);
                }
            }
        }
        let mut value = Value::Object(line);
        redact_value(&mut value);
        let text = openchums_util::redact(&value.to_string());
        let mut sink = self.sink.lock().unwrap_or_else(|p| p.into_inner());
        let _ = writeln!(sink, "{text}");
        let _ = sink.flush();
    }

    pub fn error(&self, event: &str, fields: Value) {
        self.log(LogLevel::Error, event, fields)
    }
    pub fn warn(&self, event: &str, fields: Value) {
        self.log(LogLevel::Warn, event, fields)
    }
    pub fn info(&self, event: &str, fields: Value) {
        self.log(LogLevel::Info, event, fields)
    }
    pub fn debug(&self, event: &str, fields: Value) {
        self.log(LogLevel::Debug, event, fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openchums_protocol::EpochMs;

    struct Fixed;
    impl Clock for Fixed {
        fn now(&self) -> EpochMs {
            EpochMs::new(1_763_366_400_000).unwrap()
        }
    }

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);
    impl Write for Buffer {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn lines(b: &Buffer) -> Vec<Value> {
        String::from_utf8(b.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn lines_are_json_with_time_level_and_event() {
        let b = Buffer::default();
        let log = Logger::new(LogLevel::Info, Arc::new(Fixed), Box::new(b.clone()));
        log.info("daemon.ready", json!({"pid": 7, "event": "spoofed"}));
        log.debug("hidden", json!({}));
        let l = lines(&b);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["event"], "daemon.ready");
        assert_eq!(l[0]["level"], "info");
        assert_eq!(l[0]["pid"], 7);
        assert_eq!(l[0]["at"], "2025-11-17T08:00:00Z");
    }

    #[test]
    fn inv_05_registered_secrets_never_reach_the_log() {
        let secret = "log-secret-\"quoted\\value-123";
        openchums_util::register_secret(secret);
        let b = Buffer::default();
        let log = Logger::new(LogLevel::Debug, Arc::new(Fixed), Box::new(b.clone()));
        log.error(
            "connector.failed",
            json!({"message": format!("token {secret} refused"), "nested": [{"k": secret}]}),
        );
        let raw = String::from_utf8(b.0.lock().unwrap().clone()).unwrap();
        assert!(!raw.contains("log-secret"), "{raw}");
        assert!(raw.contains("[REDACTED]"));
    }
}
