//! Stack-safe JSON for list responses that may contain deeply nested comment objects.

use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::mem;

pub(super) struct DeepJson(pub(super) Value);

impl DeepJson {
    pub(super) fn parse(text: &str) -> serde_json::Result<Self> {
        let mut deserializer = serde_json::Deserializer::from_str(text);
        deserializer.disable_recursion_limit();
        let value = Self::deserialize(serde_stacker::Deserializer::new(&mut deserializer))?;
        deserializer.end()?;
        Ok(value)
    }
}

impl Drop for DeepJson {
    fn drop(&mut self) {
        let mut value = mem::take(&mut self.0);
        let mut pending = Vec::new();
        loop {
            match value {
                Value::Array(items) => pending.extend(items),
                Value::Object(fields) => pending.extend(fields.into_iter().map(|(_, item)| item)),
                _ => {}
            }
            let Some(next) = pending.pop() else { break };
            value = next;
        }
    }
}

impl<'de> Deserialize<'de> for DeepJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(DeepVisitor)
    }
}

struct DeepVisitor;

impl<'de> Visitor<'de> for DeepVisitor {
    type Value = DeepJson;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON data")
    }

    fn visit_unit<E>(self) -> Result<DeepJson, E> {
        Ok(DeepJson(Value::Null))
    }

    fn visit_bool<E>(self, value: bool) -> Result<DeepJson, E> {
        Ok(DeepJson(Value::from(value)))
    }

    fn visit_i64<E>(self, value: i64) -> Result<DeepJson, E> {
        Ok(DeepJson(Value::from(value)))
    }

    fn visit_u64<E>(self, value: u64) -> Result<DeepJson, E> {
        Ok(DeepJson(Value::from(value)))
    }

    fn visit_f64<E>(self, value: f64) -> Result<DeepJson, E> {
        Ok(DeepJson(Value::from(value)))
    }

    fn visit_str<E>(self, value: &str) -> Result<DeepJson, E> {
        Ok(DeepJson(Value::from(value)))
    }

    fn visit_string<E>(self, value: String) -> Result<DeepJson, E> {
        Ok(DeepJson(Value::from(value)))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<DeepJson, A::Error> {
        // Guard completed children too, since decoding a later sibling can fail.
        let mut items = Vec::<DeepJson>::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(DeepJson(Value::Array(
            items
                .into_iter()
                .map(|mut item| mem::take(&mut item.0))
                .collect(),
        )))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<DeepJson, A::Error> {
        let mut fields = BTreeMap::<String, DeepJson>::new();
        while let Some((name, item)) = map.next_entry()? {
            fields.insert(name, item);
        }
        Ok(DeepJson(Value::Object(
            fields
                .into_iter()
                .map(|(name, mut item)| (name, mem::take(&mut item.0)))
                .collect(),
        )))
    }
}
