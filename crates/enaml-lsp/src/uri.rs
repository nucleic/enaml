use std::path::{Path, PathBuf};

use tower_lsp::lsp_types::Url;

pub fn path_to_uri(path: &Path) -> Result<Url, String> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(path)
    };
    Url::from_file_path(&absolute)
        .map_err(|_| format!("cannot convert path to file URI: {}", absolute.display()))
}

pub fn uri_to_path(uri: &Url) -> Result<PathBuf, String> {
    uri.to_file_path()
        .map_err(|_| format!("URI is not a file URI: {uri}"))
}

#[cfg(test)]
mod tests {
    use super::{path_to_uri, uri_to_path};
    use std::path::Path;

    #[test]
    fn round_trips_absolute_file_path() {
        let path = if cfg!(windows) {
            Path::new(r"C:\Work\Main.enaml")
        } else {
            Path::new("/tmp/Main.enaml")
        };
        let uri = path_to_uri(path).unwrap();
        let round_trip = uri_to_path(&uri).unwrap();
        assert_eq!(round_trip, path);
        assert!(uri.as_str().starts_with("file://"));
    }

    #[test]
    fn rejects_non_file_uri() {
        let uri = tower_lsp::lsp_types::Url::parse("https://example.com/Main.enaml").unwrap();
        assert!(uri_to_path(&uri).is_err());
    }
}
