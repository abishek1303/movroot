use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

/// Parses a response with unambiguous object keys. Serde's default Value
/// deserializer accepts repeated keys, which can hide conflicting fields.
pub(super) fn strict_value(text: &str) -> Result<Value, serde_json::Error> {
    let mut parser = serde_json::Deserializer::from_str(text);
    let value = Json::deserialize(&mut parser)?;
    parser.end()?;
    Ok(value.0)
}

struct Json(Value);
impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(parser: D) -> Result<Self, D::Error> {
        parser.deserialize_any(JsonVisitor).map(Self)
    }
}

struct JsonVisitor;
impl<'de> Visitor<'de> for JsonVisitor {
    type Value = Value;

    fn expecting(&self, format: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        format.write_str("JSON with unique object keys")
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(Value::from(value))
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(Value::from(value))
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        Ok(Value::from(value))
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut result = Vec::new();
        while let Some(Json(value)) = seq.next_element()? {
            result.push(value);
        }
        Ok(Value::Array(result))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut result = Map::new();
        while let Some((key, Json(value))) = map.next_entry::<String, Json>()? {
            if result.insert(key, value).is_some() {
                return Err(de::Error::custom("duplicate response key"));
            }
        }
        Ok(Value::Object(result))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_repeated_and_trailing_keys() {
        assert!(super::strict_value(r#"{"choices":[{"f":"f1","f":"f2"}]}"#).is_err());
        assert!(super::strict_value(r#"{"choices":[]} {}"#).is_err());
        assert!(super::strict_value(r#"{"choices":[]}"#).is_ok());
    }
}
