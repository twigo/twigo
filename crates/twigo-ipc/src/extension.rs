use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Gvr, Overview, RowHealth};

/// The extensions installed and those the store offers (ARCHITECTURE 5.3),
/// each by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Extensions {
    /// The folder as a person names it, from `~` where it is under the home
    /// directory. It need not exist.
    pub folder: String,
    pub installed: Vec<Extension>,
    /// None until the store's index was read.
    pub offered: Option<Vec<OfferedExtension>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Extension {
    pub name: String,
    /// Its logo, the text of an SVG that is only ever drawn as an image.
    pub icon: Option<String>,
    /// A folder of the person's, which only they change, and not one the
    /// store installed.
    pub own: bool,
    pub file: ExtensionFile,
}

/// An extension of the store that this Twigo can use, in its one version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct OfferedExtension {
    pub name: String,
    /// As [`Extension::icon`].
    pub icon: Option<String>,
    pub about: ExtensionAbout,
}

/// What an extension's file says of itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ExtensionAbout {
    pub title: String,
    pub version: String,
    pub summary: String,
    pub homepage: Option<String>,
    pub kinds: Vec<ExtensionKind>,
}

/// What an extension's file came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum ExtensionFile {
    Used(ExtensionAbout),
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

/// Asks what an extension, offered or installed, would show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PreviewExtension {
    pub name: String,
    /// Where the objects are, none where no cluster at hand serves the kind.
    pub of: Option<PreviewOf>,
}

/// The extension's main kind, the first that it gives a place, as a space
/// serves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PreviewOf {
    pub space: String,
    /// The space's namespaces, none for all.
    pub namespaces: Vec<String>,
    pub gvr: Gvr,
    pub namespaced: bool,
}

/// What an extension would show of its main kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ExtensionPreview {
    /// Of the cluster's objects, and not of the examples that come with it,
    /// which stand in where the cluster has none or lets none be read.
    pub yours: bool,
    /// How many objects there are.
    pub total: u32,
    /// None where not every object was read.
    pub counts: Option<PreviewCounts>,
    /// The first few, the worst first.
    pub rows: Vec<PreviewRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PreviewCounts {
    pub failing: u32,
    pub pending: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PreviewRow {
    pub namespace: Option<String>,
    pub name: String,
    pub health: Option<RowHealth>,
    /// The object's page with the extension in use.
    pub overview: Overview,
}
