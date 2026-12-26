//! Plain data that crosses the boundary in both directions: numbers,
//! strings, symbols, booleans, characters, lists and vectors. Procedures and
//! other Scheme objects never leave Scheme (they become [`Value::Opaque`]).

use crate::sys;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Char(char),
    Str(String),
    Sym(String),
    /// A proper list.
    List(Vec<Value>),
    /// An improper list: items, then the final cdr. `(a . b)` is
    /// `Dotted([a], b)`.
    Dotted(Vec<Value>, Box<Value>),
    Vector(Vec<Value>),
    /// Anything else (procedures, records, ports).
    Opaque,
}

impl Value {
    pub fn str(s: impl Into<String>) -> Value {
        Value::Str(s.into())
    }

    pub fn sym(s: impl Into<String>) -> Value {
        Value::Sym(s.into())
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) | Value::Sym(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            Value::Float(f) => Some(*f as i64),
            _ => None,
        }
    }

    /// False only for `#f`, as in Scheme.
    pub fn truthy(&self) -> bool {
        !matches!(self, Value::Bool(false))
    }

    /// The items of a proper list or vector (empty for anything else).
    pub fn items(&self) -> &[Value] {
        match self {
            Value::List(v) | Value::Vector(v) => v,
            _ => &[],
        }
    }

    /// In an association list `((key . value) ...)` or `((key value ...))`,
    /// the value for `key`: the cdr of a dotted pair, or the single item
    /// after the key (the rest as a list if there are more).
    pub fn get(&self, key: &str) -> Option<Value> {
        for entry in self.items() {
            match entry {
                Value::Dotted(head, tail) if head.len() == 1 && head[0].as_str() == Some(key) => {
                    return Some((**tail).clone());
                }
                Value::List(v) if v.first().and_then(Value::as_str) == Some(key) => {
                    return Some(match v.len() {
                        1 => Value::Nil,
                        2 => v[1].clone(),
                        _ => Value::List(v[1..].to_vec()),
                    });
                }
                _ => {}
            }
        }
        None
    }

    /// Like [`Value::get`] for keys whose value is a list: `(key a b ...)`
    /// gives `[a, b, ...]` even when there is only one item.
    pub fn get_list(&self, key: &str) -> Option<Vec<Value>> {
        for entry in self.items() {
            match entry {
                Value::Dotted(head, tail) if head.first().and_then(Value::as_str) == Some(key) => {
                    let mut v = head[1..].to_vec();
                    v.extend(tail.items().iter().cloned());
                    return Some(v);
                }
                Value::List(v) if v.first().and_then(Value::as_str) == Some(key) => return Some(v[1..].to_vec()),
                _ => {}
            }
        }
        None
    }

    pub fn get_str(&self, key: &str) -> Option<String> {
        self.get(key).and_then(|v| v.as_str().map(str::to_string))
    }

    pub fn get_int(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(|v| v.as_int())
    }

    /// Builds the Scheme object. Only on the Scheme thread; keep the result
    /// on the stack (or protect it) until Scheme has it.
    pub fn to_scheme(&self) -> sys::ptr {
        unsafe {
            match self {
                Value::Nil => sys::hs_nil(),
                Value::Bool(b) => crate::boolean(*b),
                Value::Int(n) => sys::hs_integer(*n),
                Value::Float(f) => sys::hs_flonum(*f),
                Value::Char(c) => sys::hs_char(*c as u32),
                Value::Str(s) => crate::string(s),
                Value::Sym(s) => crate::sym(s),
                Value::List(v) => {
                    let mut l = sys::hs_nil();
                    for x in v.iter().rev() {
                        l = sys::hs_cons(x.to_scheme(), l);
                    }
                    l
                }
                Value::Dotted(v, tail) => {
                    let mut l = tail.to_scheme();
                    for x in v.iter().rev() {
                        l = sys::hs_cons(x.to_scheme(), l);
                    }
                    l
                }
                Value::Vector(v) => {
                    // Filled in place: items held in a Rust Vec would be
                    // invisible to the collector.
                    let vec = sys::hs_make_vector(v.len(), sys::hs_false());
                    for (i, x) in v.iter().enumerate() {
                        sys::hs_vector_set(vec, i, x.to_scheme());
                    }
                    vec
                }
                Value::Opaque => sys::hs_unspecified(),
            }
        }
    }

    /// Copies a Scheme object. Lists are walked iteratively, so long lists
    /// do not recurse.
    ///
    /// # Safety
    /// `x` must be a live Scheme object, read on the Scheme thread.
    pub unsafe fn from_scheme(x: sys::ptr) -> Value {
        unsafe {
            if sys::hs_is_integer(x) != 0 {
                return Value::Int(sys::hs_integer_value(x));
            }
            // Other reals (bignums, fractions, floats) as floats.
            if sys::hs_is_real(x) != 0 {
                return Value::Float(sys::hs_real_value(x));
            }
            if sys::hs_is_null(x) != 0 {
                return Value::Nil;
            }
            if sys::hs_is_false(x) != 0 {
                return Value::Bool(false);
            }
            if sys::hs_is_true(x) != 0 {
                return Value::Bool(true);
            }
            if sys::hs_is_char(x) != 0 {
                return Value::Char(char::from_u32(sys::hs_char_value(x)).unwrap_or('\u{fffd}'));
            }
            if sys::hs_is_string(x) != 0 {
                return Value::Str(crate::to_string(x).unwrap_or_default());
            }
            if sys::hs_is_symbol(x) != 0 {
                return Value::Sym(crate::to_string(sys::hs_symbol_to_string(x)).unwrap_or_default());
            }
            if sys::hs_is_pair(x) != 0 {
                let mut items = Vec::new();
                let mut p = x;
                while sys::hs_is_pair(p) != 0 {
                    items.push(Value::from_scheme(sys::hs_car(p)));
                    p = sys::hs_cdr(p);
                }
                return if sys::hs_is_null(p) != 0 {
                    Value::List(items)
                } else {
                    Value::Dotted(items, Box::new(Value::from_scheme(p)))
                };
            }
            if sys::hs_is_vector(x) != 0 {
                let n = sys::hs_vector_length(x);
                return Value::Vector((0..n).map(|i| Value::from_scheme(sys::hs_vector_ref(x, i))).collect());
            }
            Value::Opaque
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Str(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Str(s)
    }
}

impl From<i64> for Value {
    fn from(n: i64) -> Value {
        Value::Int(n)
    }
}

impl From<usize> for Value {
    fn from(n: usize) -> Value {
        Value::Int(n as i64)
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}

impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Value {
        Value::List(v)
    }
}
