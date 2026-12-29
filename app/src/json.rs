//! JSON as Scheme data, as guile-json writes it: an object is an alist with
//! symbol keys, an array a vector, `null` the symbol `null`. So
//! `{"a": [1, {"b": null}]}` is `((a . #(1 ((b . null)))))`.
//!
//! Going back, a list is an object: `(k . v)` pairs, where `(k x y)` (a
//! pair whose cdr is a list) is `k` with the object `((x ...) (y ...))`; the
//! empty list is `{}`. Write arrays as vectors (`#()` for an empty one).

use hubert_guile::Value;
use serde_json::{Map, Number, Value as Json};

pub fn to_value(j: &Json) -> Value {
    match j {
        Json::Null => Value::sym("null"),
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => n.as_i64().map_or_else(|| Value::Float(n.as_f64().unwrap_or(0.0)), Value::Int),
        Json::String(s) => Value::Str(s.clone()),
        Json::Array(a) => Value::Vector(a.iter().map(to_value).collect()),
        Json::Object(o) => Value::List(
            o.iter()
                .map(|(k, v)| match to_value(v) {
                    // (k . (x y)) is the proper list (k x y).
                    Value::List(items) => {
                        let mut l = vec![Value::sym(k.as_str())];
                        l.extend(items);
                        Value::List(l)
                    }
                    Value::Nil => Value::List(vec![Value::sym(k.as_str())]),
                    v => Value::Dotted(vec![Value::sym(k.as_str())], Box::new(v)),
                })
                .collect(),
        ),
    }
}

pub fn from_value(v: &Value) -> Json {
    match v {
        Value::Nil => Json::Object(Map::new()),
        Value::Bool(b) => Json::Bool(*b),
        Value::Int(n) => Json::Number((*n).into()),
        Value::Float(f) => Number::from_f64(*f).map_or(Json::Null, Json::Number),
        Value::Char(c) => Json::String(c.to_string()),
        Value::Str(s) => Json::String(s.clone()),
        Value::Sym(s) if s == "null" => Json::Null,
        Value::Sym(s) => Json::String(s.clone()),
        Value::Vector(items) => Json::Array(items.iter().map(from_value).collect()),
        Value::List(items) => {
            let mut o = Map::new();
            for item in items {
                match item {
                    Value::Dotted(head, tail) if head.len() == 1 => {
                        if let Some(k) = head[0].as_str() {
                            o.insert(k.to_string(), from_value(tail));
                        }
                    }
                    Value::List(l) if !l.is_empty() => {
                        if let Some(k) = l[0].as_str() {
                            o.insert(k.to_string(), from_value(&Value::List(l[1..].to_vec())));
                        }
                    }
                    _ => {}
                }
            }
            Json::Object(o)
        }
        Value::Dotted(..) | Value::Opaque => Json::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let text = r#"{"jsonrpc":"2.0","id":3,"result":{"uri":"file:///a","range":{"start":{"line":1,"character":2}},"tags":[1,"x",null,true,{"k":{}}],"empty":[]}}"#;
        let j: Json = serde_json::from_str(text).unwrap();
        let v = to_value(&j);
        assert_eq!(from_value(&v), j);
    }

    #[test]
    fn objects_are_alists() {
        let j: Json = serde_json::from_str(r#"{"a":1,"b":{"c":"d"},"e":[2]}"#).unwrap();
        assert_eq!(
            to_value(&j),
            Value::List(vec![
                Value::Dotted(vec![Value::sym("a")], Box::new(Value::Int(1))),
                Value::List(vec![Value::sym("b"), Value::Dotted(vec![Value::sym("c")], Box::new(Value::str("d")))]),
                Value::Dotted(vec![Value::sym("e")], Box::new(Value::Vector(vec![Value::Int(2)]))),
            ])
        );
    }
}
