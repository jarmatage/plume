//! The documents the client has open, with their unsaved text.

use std::collections::BTreeMap;
use std::path::PathBuf;

use lsp_types::{TextDocumentContentChangeEvent, Uri};

use super::uri::file_path;

/// An open document.
pub struct Document {
    /// The URI as the client sent it, which diagnostics are published for.
    pub uri: Uri,
    /// The file it is, for a `file` URI: absolute and normalized.
    pub path: Option<PathBuf>,
    /// The version the client gave the text.
    pub version: i32,
    /// The text in the editor.
    pub text: String,
}

/// The open documents, by URI as the client sent it.
#[derive(Default)]
pub struct Documents {
    by_uri: BTreeMap<String, Document>,
}

impl Documents {
    /// Opens a document, replacing one already open under that URI.
    pub fn open(&mut self, uri: Uri, version: i32, text: String) {
        let path = file_path(uri.as_str());
        self.by_uri.insert(
            uri.as_str().to_owned(),
            Document {
                uri,
                path,
                version,
                text,
            },
        );
    }

    /// Gives an open document a new version, and the text of the last of
    /// `changes`: with full synchronization each one is the whole text. A
    /// change of a range, which the server never asked for, is ignored.
    /// Whether the document is open.
    pub fn change(
        &mut self,
        uri: &Uri,
        version: i32,
        changes: Vec<TextDocumentContentChangeEvent>,
    ) -> bool {
        let Some(document) = self.by_uri.get_mut(uri.as_str()) else {
            return false;
        };
        document.version = version;
        if let Some(change) = changes.into_iter().rfind(|change| change.range.is_none()) {
            document.text = change.text;
        }
        true
    }

    /// The open document under `uri`.
    pub fn get(&self, uri: &Uri) -> Option<&Document> {
        self.by_uri.get(uri.as_str())
    }

    /// Closes a document. Whether it was open.
    pub fn close(&mut self, uri: &Uri) -> bool {
        self.by_uri.remove(uri.as_str()).is_some()
    }

    /// The open documents, in URI order.
    pub fn iter(&self) -> impl Iterator<Item = &Document> {
        self.by_uri.values()
    }

    /// The text of each open file by its path: what the workspace reads
    /// instead of the file on disk.
    pub fn overlays(&self) -> BTreeMap<PathBuf, String> {
        self.iter()
            .filter_map(|document| Some((document.path.clone()?, document.text.clone())))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn uri(text: &str) -> Uri {
        Uri::from_str(text).unwrap()
    }

    fn full(text: &str) -> TextDocumentContentChangeEvent {
        TextDocumentContentChangeEvent {
            range: None,
            range_length: None,
            text: text.to_owned(),
        }
    }

    #[test]
    fn documents_follow_open_change_and_close() {
        let mut documents = Documents::default();
        let (a, untitled) = (uri("file:///w/a%20b.tcl"), uri("untitled:Untitled-1"));
        documents.open(a.clone(), 1, "one".to_owned());
        documents.open(untitled.clone(), 1, "scratch".to_owned());
        assert_eq!(
            documents.overlays(),
            BTreeMap::from([(PathBuf::from("/w/a b.tcl"), "one".to_owned())])
        );

        // The last change is the text.
        assert!(documents.change(&a, 2, vec![full("two"), full("three")]));
        let document = documents.iter().next().unwrap();
        assert_eq!(document.uri, a);
        assert_eq!((document.version, document.text.as_str()), (2, "three"));

        // No change at all still moves the version.
        assert!(documents.change(&a, 3, Vec::new()));
        let document = documents.iter().next().unwrap();
        assert_eq!((document.version, document.text.as_str()), (3, "three"));

        // A change of a range is not a whole text.
        let ranged = TextDocumentContentChangeEvent {
            range: Some(lsp_types::Range::default()),
            range_length: None,
            text: "x".to_owned(),
        };
        assert!(documents.change(&a, 4, vec![ranged]));
        assert_eq!(documents.iter().next().unwrap().text, "three");

        assert!(!documents.change(&uri("file:///w/closed.tcl"), 1, vec![full("x")]));
        assert!(documents.close(&a));
        assert!(!documents.close(&a));
        assert!(documents.overlays().is_empty());
        assert_eq!(documents.iter().count(), 1);
        assert!(documents.iter().next().unwrap().path.is_none());
    }
}
