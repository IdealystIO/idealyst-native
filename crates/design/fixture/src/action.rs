//! Registered actions, which the format-3 definitions call by name.

pub mod toast {
    use runtime_core::declarative_fn;

    /// Show a short message.
    #[declarative_fn(name = "toast.show")]
    pub fn show(_message: String) {}
}
