pub mod position;
pub mod snapshot;

pub use position::{
    ConversionError, LineIndex, Position, Range,
};
pub use snapshot::DocumentSnapshot;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn package_version_is_available() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }
}
