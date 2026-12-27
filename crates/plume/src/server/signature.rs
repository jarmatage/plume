//! `textDocument/signatureHelp`: the signature of the call the position is
//! in, from the document's current text, as completion reads it.

use std::ops::Range;

use lsp_types::{
    Documentation, ParameterInformation, ParameterLabel, SignatureHelp, SignatureHelpParams,
    SignatureInformation,
};
use plume_analysis::{Navigation, analyze, parse_source};

use super::Server;
use super::diagnostics::offset;

/// The parameter at `active` of `label`: by its offsets in UTF-16 units for
/// a client that reads them, else by its text.
fn parameter(label: &str, active: Range<usize>, offsets: bool) -> Option<ParameterLabel> {
    let units = |end: usize| u32::try_from(label.get(..end)?.encode_utf16().count()).ok();
    Some(if offsets {
        ParameterLabel::LabelOffsets([units(active.start)?, units(active.end)?])
    } else {
        ParameterLabel::Simple(label.get(active)?.to_owned())
    })
}

impl Server<'_> {
    /// The signature at a position of an open document; `None` when the
    /// document isn't open, its settings are broken or no call plume knows
    /// is there.
    pub(super) fn signature_help(&mut self, params: SignatureHelpParams) -> Option<SignatureHelp> {
        let position = params.text_document_position_params;
        let now = self.current(&position.text_document.uri)?;
        let parsed = parse_source(&now.text, &now.registry);
        let model = analyze(&parsed, &now.registry);
        let navigation = Navigation {
            model: &model,
            registry: &now.registry,
            path: now.path.as_deref(),
            workspace: self.workspace.as_ref(),
        };
        let at = offset(&now.indexed.index, now.indexed.bom, position.position);
        let found = navigation.signature_at(at)?;
        // Without a parameter to mark, none is sent: a client takes a
        // missing `activeParameter` for the first.
        let parameters = found.active.and_then(|active| {
            let label = parameter(&found.label, active, self.client.label_offsets)?;
            Some(vec![ParameterInformation {
                label,
                documentation: None,
            }])
        });
        let active_parameter = parameters.is_some().then_some(0);
        Some(SignatureHelp {
            signatures: vec![SignatureInformation {
                label: found.label,
                documentation: found.doc.map(Documentation::String),
                parameters,
                active_parameter: None,
            }],
            active_signature: Some(0),
            active_parameter,
        })
    }
}
