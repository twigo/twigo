use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::{Gvr, Overview, ResourceRef, RowHealth};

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
    pub actions: Vec<ExtensionAction>,
}

/// What an extension lets a person do with an object of a kind. Whether it
/// can be done now is the object's to say ([`crate::Header::actions`],
/// [`ActionForm::refused`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ExtensionAction {
    /// By which a plan names it.
    pub name: String,
    pub title: String,
    /// None for Twigo's own.
    pub icon: Option<ActionIcon>,
    /// The object's page has it as a button of its own, not in the menu, and
    /// the bar over marked rows folds it last.
    pub pinned: bool,
    /// Several objects can be given it at once.
    pub many: bool,
    /// It has a form to fill in.
    pub asks: bool,
    pub writes: ActionWrites,
}

/// The one thing an action writes, which is what RBAC has to allow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "what", rename_all = "camelCase")]
pub enum ActionWrites {
    /// Patches its own object.
    Object,
    /// Patches its own object's status: the `status` subresource where the
    /// cluster serves one for the kind, else the object.
    Status,
    /// Creates an object of another kind.
    Create {
        group: String,
        version: String,
        kind: String,
        /// It may go to another namespace than its object's, so what RBAC
        /// allows there says nothing of it.
        elsewhere: bool,
    },
}

/// An action's icon, one of the words an extension's file writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ActionIcon {
    Sync,
    Restart,
    Back,
    Stop,
    Pause,
    Resume,
    Create,
    Edit,
    Approve,
    Upgrade,
    Archive,
    Key,
}

/// An action of an extension on the kind of the object at hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ActionRef {
    /// The extension's name.
    pub extension: String,
    /// The action's name in the extension's kind.
    pub name: String,
}

/// An action that a row of an extension's table offers, with what it fills
/// in of the action's form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct RowAction {
    #[serde(flatten)]
    pub of: ActionRef,
    pub title: String,
    #[ts(type = "Record<string, unknown>")]
    pub inputs: BTreeMap<String, Value>,
}

/// An extension's action on objects of one kind, with what the person has
/// filled in of its form so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ActionRequest {
    pub space: String,
    #[serde(flatten)]
    pub of: ActionRef,
    pub targets: Vec<ResourceRef>,
    /// The inputs the person touched, by their names; each of the others has
    /// its default, computed for each object.
    #[ts(type = "Record<string, unknown>")]
    pub inputs: BTreeMap<String, Value>,
}

/// What an action asks before it is planned, for the values given so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ActionForm {
    /// What is asked, as `Sync: widget web in shop on dev`, until a plan says
    /// it of the objects it is for.
    pub question: String,
    /// Why it cannot be done with any of the objects now, none where it can.
    pub refused: Option<String>,
    /// The inputs to show, in their order. One that several objects have
    /// different options for is not among them, and keeps its default.
    pub inputs: Vec<FormInput>,
    /// What failed in the extension on these objects, a line each with its
    /// place in the file.
    pub faults: Vec<String>,
    /// Whether it can be planned with these values.
    pub ready: bool,
}

/// One input of an action's form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FormInput {
    pub name: String,
    pub title: String,
    /// Whether it has to hold something before there is a plan.
    pub required: bool,
    pub field: FormField,
    /// Why the value given, or its default, cannot be used; `field` then
    /// holds none.
    pub problem: Option<String>,
}

/// How an input is asked, with its value: none where nothing is chosen, and
/// where several objects each keep a default of their own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FormField {
    Text {
        value: Option<String>,
    },
    Flag {
        value: Option<bool>,
    },
    /// One of the options.
    Choice {
        #[ts(type = "unknown")]
        value: Option<Value>,
        options: Vec<FormOption>,
    },
    /// Any of the options.
    Choices {
        #[ts(type = "Array<unknown> | null")]
        value: Option<Vec<Value>>,
        options: Vec<FormOption>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FormOption {
    #[ts(type = "unknown")]
    pub value: Value,
    pub text: String,
    pub detail: Option<String>,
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
    /// None where not every object was read, and of examples.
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
    pub name: String,
    pub health: Option<RowHealth>,
    /// The object's page with the extension in use.
    pub overview: Overview,
}
