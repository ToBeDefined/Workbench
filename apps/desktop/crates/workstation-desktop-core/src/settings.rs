use serde_json::{Value, json};

pub const REMOTE_TOKEN_TTL_MS: i64 = 7 * 24 * 3600 * 1000;

pub fn remote_token_scopes(preset: &str) -> Vec<&'static str> {
    if preset == "readonly" {
        vec!["task:read", "gate:read", "evidence:read"]
    } else {
        vec![
            "task:read",
            "gate:read",
            "evidence:read",
            "repo:read",
            "gitlab:read",
            "task:submit",
            "gate:resolve",
        ]
    }
}

pub fn build_mint_remote_token_payload(preset: &str, dpop_jkt: &str, dpop_jwk: Value) -> Value {
    let prefix_len = 8.min(dpop_jkt.len());
    json!({
        "principalId": format!("desktop-{}", &dpop_jkt[..prefix_len]),
        "scopes": remote_token_scopes(preset),
        "ttlMs": REMOTE_TOKEN_TTL_MS,
        "jwk": dpop_jwk,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MintTokenOutcome {
    pub token: Option<String>,
    pub status: String,
}

pub fn reduce_mint_remote_token_result(
    result: Result<Result<Value, String>, String>,
) -> MintTokenOutcome {
    match result {
        Ok(Ok(v)) => {
            let token = v
                .get("token")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            MintTokenOutcome {
                token: Some(token),
                status: "已生成 7 天有效、绑定本机公钥的 Token（已自动填入远程 Token 输入框）"
                    .to_string(),
            }
        }
        Ok(Err(e)) => MintTokenOutcome {
            token: None,
            status: format!("签发失败（需在本机且 workstation-server 运行中）: {e}"),
        },
        Err(e) => MintTokenOutcome {
            token: None,
            status: format!("签发异常: {e}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_token_scopes_switches_between_readonly_and_operator() {
        assert_eq!(
            remote_token_scopes("readonly"),
            vec!["task:read", "gate:read", "evidence:read"]
        );
        assert_eq!(
            remote_token_scopes("operator"),
            vec![
                "task:read",
                "gate:read",
                "evidence:read",
                "repo:read",
                "gitlab:read",
                "task:submit",
                "gate:resolve",
            ]
        );
        assert_eq!(
            remote_token_scopes("other"),
            remote_token_scopes("operator")
        );
    }

    #[test]
    fn build_mint_remote_token_payload_formats_principal_scopes_ttl_and_jwk() {
        let jwk = json!({ "kty": "OKP", "crv": "Ed25519", "x": "abc" });
        let payload = build_mint_remote_token_payload("readonly", "0123456789abcdef", jwk.clone());
        assert_eq!(payload["principalId"], "desktop-01234567");
        assert_eq!(
            payload["scopes"],
            json!(["task:read", "gate:read", "evidence:read"])
        );
        assert_eq!(payload["ttlMs"], REMOTE_TOKEN_TTL_MS);
        assert_eq!(payload["jwk"], jwk);

        // Short thumbprint does not panic
        let short = build_mint_remote_token_payload("operator", "abc", json!({}));
        assert_eq!(short["principalId"], "desktop-abc");
    }

    #[test]
    fn reduce_mint_remote_token_result_maps_success_rpc_error_and_task_error() {
        let ok = reduce_mint_remote_token_result(Ok(Ok(json!({ "token": "tok_123" }))));
        assert_eq!(ok.token.as_deref(), Some("tok_123"));
        assert_eq!(
            ok.status,
            "已生成 7 天有效、绑定本机公钥的 Token（已自动填入远程 Token 输入框）"
        );

        let rpc_err = reduce_mint_remote_token_result(Ok(Err("connection refused".into())));
        assert_eq!(rpc_err.token, None);
        assert_eq!(
            rpc_err.status,
            "签发失败（需在本机且 workstation-server 运行中）: connection refused"
        );

        let task_err = reduce_mint_remote_token_result(Err("join panic".into()));
        assert_eq!(task_err.token, None);
        assert_eq!(task_err.status, "签发异常: join panic");
    }
}
