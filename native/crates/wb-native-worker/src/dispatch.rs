use serde_json::{json, Value};
use std::path::Path;
use std::thread;
use std::time::Duration;

pub const MAX_FRAME_BYTES: u32 = 16 * 1024 * 1024;

fn non_empty_str(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

pub fn validate_params(method: &str, params: &Value) -> Result<(), (String, String)> {
    match method {
        "cmd.analyze" => {
            let ok = params.as_str().map(|s| !s.trim().is_empty()).unwrap_or(false)
                || non_empty_str(params.get("source")).is_some()
                || non_empty_str(params.get("command")).is_some();
            if ok {
                Ok(())
            } else {
                Err(("INVALID_PARAMS".to_string(), "cmd.analyze requires non-empty string 'source' (or 'command')".to_string()))
            }
        }
        "log.digestFile" => {
            let has_path = non_empty_str(params.get("filePath")).is_some() || non_empty_str(params.get("file_path")).is_some();
            if !has_path {
                return Err(("INVALID_PARAMS".to_string(), "log.digestFile requires 'filePath'".to_string()));
            }
            if let Some(mb) = params.get("maxBytes") {
                if !mb.is_null() && !mb.is_u64() {
                    return Err(("INVALID_PARAMS".to_string(), "maxBytes must be a non-negative integer when provided".to_string()));
                }
            }
            Ok(())
        }
        "log.digestText" => {
            if params.get("text").and_then(Value::as_str).is_some() {
                Ok(())
            } else {
                Err(("INVALID_PARAMS".to_string(), "log.digestText requires string 'text'".to_string()))
            }
        }
        "tree.compute" => {
            let wt = non_empty_str(params.get("worktree"))
                .or_else(|| non_empty_str(params.get("worktreePath")))
                .or_else(|| non_empty_str(params.get("path")));
            match wt {
                Some(p) => {
                    if Path::new(p).is_dir() {
                        Ok(())
                    } else {
                        Err(("INVALID_PARAMS".to_string(), format!("worktree directory does not exist: {p}")))
                    }
                }
                None => Err(("INVALID_PARAMS".to_string(), "tree.compute requires 'worktree' path".to_string())),
            }
        }
        "ping" | "version" | "panic_test" | "test_panic" | "debug.panic" | "hang" | "test_hang" | "debug.hang" | "crash_test" | "test_crash" | "debug.crash" => Ok(()),
        _ => Err(("METHOD_NOT_FOUND".to_string(), format!("unknown method '{method}'"))),
    }
}

pub fn dispatch(method: &str, params: &Value) -> Result<Value, (String, String)> {
    match method {
        "ping" => return Ok(json!({
            "pong": true,
            "pid": std::process::id(),
            "protocol": "u32le-json",
        })),
        "version" => return Ok(json!({
            "name": "wb-native-worker",
            "version": env!("CARGO_PKG_VERSION"),
            "pid": std::process::id(),
            "maxFrameBytes": MAX_FRAME_BYTES,
            "engines": ["cmd.analyze", "log.digestFile", "tree.compute"],
        })),
        "panic_test" | "test_panic" | "debug.panic" => {
            panic!("intentional panic_test request for crash isolation verification")
        }
        "hang" | "test_hang" | "debug.hang" => {
            let sleep_ms = params
                .get("sleepMs")
                .or_else(|| params.get("sleep_ms"))
                .and_then(Value::as_u64)
                .unwrap_or(60_000)
                .min(3_600_000);
            thread::sleep(Duration::from_millis(sleep_ms));
            return Ok(json!({ "sleptMs": sleep_ms }));
        }
        "crash_test" | "test_crash" | "debug.crash" => {
            std::process::exit(42);
        }
        _ => {}
    }

    validate_params(method, params)?;
    match method {
        "cmd.analyze" => Ok(wb_cmd_guard::handle(params)),
        "log.digestFile" | "log.digestText" => Ok(wb_log_digest::handle(params)),
        "tree.compute" => Ok(wb_tree_hash::handle(params)),
        _ => Err(("METHOD_NOT_FOUND".to_string(), format!("unknown method '{method}'"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("wb-dispatch-test-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn routes_cmd_analyze_and_validates_params() {
        let ok = dispatch("cmd.analyze", &json!({ "source": "ls -la" })).unwrap();
        assert_eq!(ok["parseOk"], true);
        assert_eq!(ok["invocations"][0]["program"], "ls");

        let err = dispatch("cmd.analyze", &json!({})).unwrap_err();
        assert_eq!(err.0, "INVALID_PARAMS");
    }

    #[test]
    fn routes_log_digest_and_tree_compute() {
        let log = dispatch("log.digestFile", &json!({ "filePath": "/nonexistent/wb-file.log" })).unwrap();
        assert!(log.get("error").is_some() || log.get("ioError").is_some());

        let dir = tmp_dir("tree");
        fs::write(dir.join("a.txt"), "abc\n").unwrap();
        let tree = dispatch("tree.compute", &json!({ "worktree": dir.to_str().unwrap(), "verifyGit": false })).unwrap();
        assert!(tree["treeOid"].as_str().unwrap().len() == 40);
        assert_eq!(tree["fileCount"], 1);

        let missing = dispatch("tree.compute", &json!({ "worktree": "/definitely/missing/dir" })).unwrap_err();
        assert_eq!(missing.0, "INVALID_PARAMS");
        fs::remove_dir_all(&dir).ok();
    }
}
