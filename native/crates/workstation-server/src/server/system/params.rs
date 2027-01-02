use crate::types::*;
use serde::Serialize;
use serde_json::Value;

pub(super) fn encode_dto<T: Serialize>(value: T) -> RpcResult<Value> {
    serde_json::to_value(value).map_err(|e| RpcError::internal(e.to_string()))
}

pub(super) fn req_str<'a>(params: &'a Value, key: &str, msg: &str) -> RpcResult<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid(msg))
}

pub(super) fn parse_pool_import(params: &Value) -> (Vec<String>, Vec<String>, Option<String>) {
    let paths = params
        .get("paths")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let labels = params
        .get("labels")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let reset_cmd = params
        .get("resetCmd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (paths, labels, reset_cmd)
}

pub(super) fn parse_create_token(
    params: &Value,
) -> (
    String,
    Vec<String>,
    Option<i64>,
    Option<workstation_application::JwkParams>,
) {
    let scopes = params
        .get("scopes")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_else(|| vec!["task:read".into(), "gate:read".into()]);
    let pid = params
        .get("principalId")
        .and_then(Value::as_str)
        .unwrap_or("remote-user")
        .to_string();
    let ttl = params
        .get("ttlMs")
        .and_then(Value::as_i64)
        .or(Some(7 * 24 * 3_600_000));
    let jwk = params
        .get("jwk")
        .map(workstation_application::JwkParams::from_rpc_value);
    (pid, scopes, ttl, jwk)
}
