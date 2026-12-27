use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The extensions of the person's folder (ARCHITECTURE 5.3), by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Extensions {
    /// The folder as a person names it, from `~` where it is under the home
    /// directory. It need not exist.
    pub folder: String,
    pub installed: Vec<Extension>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Extension {
    /// Its folder's name.
    pub name: String,
    /// Its logo, the text of an SVG that is only ever drawn as an image.
    pub icon: Option<String>,
    pub file: ExtensionFile,
}

/// What an extension's file came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum ExtensionFile {
    Used {
        title: String,
        version: String,
        summary: String,
        homepage: Option<String>,
        kinds: Vec<ExtensionKind>,
    },
    /// None of it is in use.
    Refused {
        /// Where the fault is: a line, or a place such as
        /// `kinds[0].overview.vitals[1].value`; none where it is no one place.
        at: Option<String>,
        message: String,
    },
}

/// A kind an extension speaks of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ExtensionKind {
    pub group: String,
    pub kind: String,
    pub resource: String,
    pub place: Option<ExtensionPlace>,
}

/// A kind's row in the side bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ExtensionPlace {
    /// The caption the row stands under.
    pub group: String,
    pub title: String,
}
