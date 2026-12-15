//! MIT replacement for option-ext 0.2 (used by dirs-sys on Linux only), so no MPL-2.0 code ships.
//! Copyright (c) 2026 TekTribe / Napištu. MIT licence, see the LICENSE file at the repo root.

/// Extra methods for Option.
pub trait OptionExt<T> {
    /// True when the option holds a value equal to x.
    fn contains<U>(&self, x: &U) -> bool
    where
        U: PartialEq<T>;
    /// f(value), or default when empty.
    fn map_or2<U, F: FnOnce(T) -> U>(self, f: F, default: U) -> U;
    /// f(value), or default() when empty.
    fn map_or_else2<U, F: FnOnce(T) -> U, D: FnOnce() -> U>(self, f: F, default: D) -> U;
}

impl<T> OptionExt<T> for Option<T> {
    fn contains<U>(&self, x: &U) -> bool
    where
        U: PartialEq<T>,
    {
        match self {
            Some(v) => x == v,
            None => false,
        }
    }
    fn map_or2<U, F: FnOnce(T) -> U>(self, f: F, default: U) -> U {
        match self {
            Some(v) => f(v),
            None => default,
        }
    }
    fn map_or_else2<U, F: FnOnce(T) -> U, D: FnOnce() -> U>(self, f: F, default: D) -> U {
        match self {
            Some(v) => f(v),
            None => default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OptionExt;
    #[test]
    fn behaves_like_option_helpers() {
        assert!(Some(3).contains(&3));
        assert!(!Some(3).contains(&4));
        assert!(!None::<i32>.contains(&3));
        assert_eq!(Some(2).map_or2(|v| v * 2, 0), 4);
        assert_eq!(None::<i32>.map_or2(|v| v * 2, 7), 7);
        assert_eq!(None::<i32>.map_or_else2(|v| v * 2, || 9), 9);
    }
}
