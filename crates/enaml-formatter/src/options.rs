#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatOptions {
    pub line_width: u16,
    pub indent_width: u8,
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            line_width: 88,
            indent_width: 4,
        }
    }
}
