//! A model's state as real signals: made from a Rust type's name and a
//! model value, written by the closed actions, read by `if`.
//!
//! The model names types as Rust spells them (`bool`, `Option<String>`), so
//! each operation maps the name to the concrete `T` the signal holds; a type
//! outside this list has no preview value (the walker notes it).

use design_model::vocab::normalize_type;
use design_model::Value;
use runtime_core::previews::State;
use runtime_core::signal;

/// State of type `ty` holding `value` (its type's default when `None`).
/// `None` for a type the walker can't make.
pub fn make(ty: &str, value: Option<&Value>) -> Option<State> {
    macro_rules! number {
        ($t:ty) => {
            Some(State::new(signal(number::<$t>(value).unwrap_or_default())))
        };
    }
    match normalize_type(ty).as_str() {
        "bool" => Some(State::new(signal(matches!(value, Some(Value::Bool(true)))))),
        "String" => Some(State::new(signal(text(value).unwrap_or_default()))),
        "Option<String>" => Some(State::new(signal(optional_text(value)))),
        "Vec<String>" => Some(State::new(signal(texts(value)))),
        "f64" => number!(f64),
        "f32" => number!(f32),
        "i32" => number!(i32),
        "i64" => number!(i64),
        "u32" => number!(u32),
        "usize" => number!(usize),
        _ => None,
    }
}

/// Set `state` (of type `ty`) to `value`, as a `set` action does. A value
/// that doesn't fit the type leaves the state alone (the model's check
/// refuses such a model first).
pub fn write(ty: &str, state: &State, value: &Value) {
    macro_rules! set {
        ($t:ty, $v:expr) => {
            if let (Some(s), Some(v)) = (state.signal::<$t>(), $v) {
                s.set(v);
            }
        };
    }
    match normalize_type(ty).as_str() {
        "bool" => set!(bool, match value {
            Value::Bool(b) => Some(*b),
            _ => None,
        }),
        "String" => set!(String, text(Some(value))),
        "Option<String>" => set!(Option<String>, Some(optional_text(Some(value)))),
        "Vec<String>" => set!(Vec<String>, Some(texts(Some(value)))),
        "f64" => set!(f64, number::<f64>(Some(value))),
        "f32" => set!(f32, number::<f32>(Some(value))),
        "i32" => set!(i32, number::<i32>(Some(value))),
        "i64" => set!(i64, number::<i64>(Some(value))),
        "u32" => set!(u32, number::<u32>(Some(value))),
        "usize" => set!(usize, number::<usize>(Some(value))),
        _ => {}
    }
}

/// Flip a `bool` state, as a `toggle` action does.
pub fn toggle(state: &State) {
    if let Some(s) = state.signal::<bool>() {
        s.update(|on| !on);
    }
}

/// Whether an `if` over a state of type `ty` shows its branch: a `bool`
/// that is true, an `Option<String>` that is `Some`. Read tracked.
pub fn truthy(ty: &str, s: &State) -> bool {
    match normalize_type(ty).as_str() {
        "bool" => s.reader::<bool>().is_some_and(|r| r()),
        "Option<String>" => s.reader::<Option<String>>().is_some_and(|r| r().is_some()),
        _ => false,
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::Text(s)) => Some(s.clone()),
        _ => None,
    }
}

fn optional_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::Text(s)) => Some(s.clone()),
        Some(Value::Some(inner)) => text(Some(inner)),
        _ => None,
    }
}

fn texts(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::List(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::Text(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A model number as `T`, `None` for another kind of value.
fn number<T: FromF64>(value: Option<&Value>) -> Option<T> {
    match value {
        Some(Value::Number(n)) => Some(T::from_f64(*n)),
        _ => None,
    }
}

trait FromF64: Default {
    fn from_f64(n: f64) -> Self;
}

macro_rules! from_f64 {
    ($($t:ty),*) => {$(
        impl FromF64 for $t {
            fn from_f64(n: f64) -> Self {
                n as $t
            }
        }
    )*};
}
from_f64!(f64, f32, i32, i64, u32, usize);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_and_toggle_write_the_typed_signal() {
        let world = runtime_world::World::new();
        // Writes are staged until the world flushes, as the driver does
        // after each event.
        let step = |f: &dyn Fn()| {
            world.enter(f);
            world.flush();
        };
        let flag = world.enter(|| make("bool", Some(&Value::Bool(false))).unwrap());
        step(&|| toggle(&flag));
        assert!(world.enter(|| truthy("bool", &flag)));
        step(&|| write("bool", &flag, &Value::Bool(false)));
        assert!(!world.enter(|| truthy("bool", &flag)));
        let name = world.enter(|| make("String", None).unwrap());
        step(&|| write("String", &name, &Value::Text("Ada".into())));
        assert_eq!(world.enter(|| name.reader::<String>().unwrap()()), "Ada");
        let err = world.enter(|| make("Option<String>", None).unwrap());
        assert!(!world.enter(|| truthy("Option<String>", &err)));
        step(&|| write("Option < String >", &err, &Value::Text("bad".into())));
        assert!(world.enter(|| truthy("Option<String>", &err)), "the type name is normalized");
        let n = world.enter(|| make("usize", Some(&Value::Number(2.0))).unwrap());
        step(&|| write("usize", &n, &Value::Number(5.0)));
        assert_eq!(world.enter(|| n.reader::<usize>().unwrap()()), 5);
        step(&|| write("usize", &n, &Value::Text("x".into())));
        assert_eq!(world.enter(|| n.reader::<usize>().unwrap()()), 5, "a value of the wrong kind is ignored");
        world.enter(|| {
            assert!(make("Vec<u8>", None).is_none());
        });
    }
}
