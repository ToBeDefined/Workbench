use schemars::JsonSchema;
use serde::de::{Deserializer, Error as DeError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum FieldPatch<T> {
    Keep,
    Set { value: T },
    Clear,
}

impl<'de, T: serde::de::DeserializeOwned> Deserialize<'de> for FieldPatch<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        Ok(match v {
            Value::Null => FieldPatch::Clear,
            Value::Object(mut obj) if obj.contains_key("op") => {
                let op = obj
                    .remove("op")
                    .and_then(|x| x.as_str().map(|s| s.to_string()))
                    .ok_or_else(|| D::Error::custom("FieldPatch.op 必须是字符串"))?;
                match op.as_str() {
                    "keep" => FieldPatch::Keep,
                    "clear" => FieldPatch::Clear,
                    "set" => {
                        let raw = obj.remove("value").unwrap_or(Value::Null);
                        let val: T = serde_json::from_value(raw).map_err(|e| {
                            D::Error::custom(format!("FieldPatch.set value 格式错误: {}", e))
                        })?;
                        FieldPatch::Set { value: val }
                    }
                    other => {
                        return Err(D::Error::custom(format!("未知 FieldPatch.op: {}", other)));
                    }
                }
            }
            other => {
                let val: T = serde_json::from_value(other)
                    .map_err(|e| D::Error::custom(format!("FieldPatch value 格式错误: {}", e)))?;
                FieldPatch::Set { value: val }
            }
        })
    }
}

impl<T> FieldPatch<T> {
    pub fn is_mutation(&self) -> bool {
        !matches!(self, FieldPatch::Keep)
    }

    pub fn into_option_value(self) -> Option<Option<T>> {
        match self {
            FieldPatch::Keep => None,
            FieldPatch::Set { value } => Some(Some(value)),
            FieldPatch::Clear => Some(None),
        }
    }
}

impl<T: Clone> FieldPatch<T> {
    pub fn apply_to(&self, target: &mut Option<T>) {
        match self {
            FieldPatch::Keep => {}
            FieldPatch::Set { value } => *target = Some(value.clone()),
            FieldPatch::Clear => *target = None,
        }
    }
}

pub mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn deserialize<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(d).map(Some)
    }

    pub fn serialize<S, T>(v: &Option<Option<T>>, s: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: Serialize,
    {
        match v {
            Some(Some(t)) => t.serialize(s),
            _ => s.serialize_none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_patch_accepts_tagged_and_plain_forms() {
        let a: FieldPatch<u64> = serde_json::from_value(serde_json::json!({"op":"clear"})).unwrap();
        assert_eq!(a, FieldPatch::Clear);
        let b: FieldPatch<u64> = serde_json::from_value(serde_json::json!(null)).unwrap();
        assert_eq!(b, FieldPatch::Clear);
        let c: FieldPatch<u64> =
            serde_json::from_value(serde_json::json!({"op":"set","value":120})).unwrap();
        assert_eq!(c, FieldPatch::Set { value: 120 });
        let d: FieldPatch<u64> = serde_json::from_value(serde_json::json!(45)).unwrap();
        assert_eq!(d, FieldPatch::Set { value: 45 });
        let e: FieldPatch<u64> = serde_json::from_value(serde_json::json!({"op":"keep"})).unwrap();
        assert!(!e.is_mutation());
        assert_eq!(
            serde_json::to_value(FieldPatch::<u64>::Clear).unwrap(),
            serde_json::json!({"op":"clear"})
        );
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct P {
        #[serde(default, deserialize_with = "double_option::deserialize")]
        timeout_sec: Option<Option<u64>>,
    }

    #[test]
    fn double_option_distinguishes_missing_null_value() {
        let p0: P = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(p0.timeout_sec, None);
        let p1: P = serde_json::from_value(serde_json::json!({"timeoutSec": null})).unwrap();
        assert_eq!(p1.timeout_sec, Some(None));
        let p2: P = serde_json::from_value(serde_json::json!({"timeoutSec": 90})).unwrap();
        assert_eq!(p2.timeout_sec, Some(Some(90)));
    }
}
