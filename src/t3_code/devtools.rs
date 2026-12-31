//! Messages of the Chrome DevTools protocol that T3 Code needs.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A command to Chrome, with its ID and the tab that it is for.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Request<'a> {
    pub(super) id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) session_id: Option<&'a str>,
    #[serde(flatten)]
    pub(super) command: Command,
}

#[derive(Serialize)]
#[serde(tag = "method", content = "params", rename_all_fields = "camelCase")]
pub(crate) enum Command {
    #[serde(rename = "Browser.close")]
    CloseBrowser,
    #[serde(rename = "Target.getTargets")]
    GetTargets,
    #[serde(rename = "Target.createTarget")]
    CreateTarget { url: &'static str },
    #[serde(rename = "Target.attachToTarget")]
    AttachToTarget { target_id: String, flatten: bool },
    #[serde(rename = "Page.enable")]
    EnablePage,
    #[serde(rename = "Runtime.enable")]
    EnableRuntime,
    #[serde(rename = "Runtime.addBinding")]
    AddBinding { name: &'static str },
    #[serde(rename = "Page.addScriptToEvaluateOnNewDocument")]
    AddPageScript { source: &'static str },
    #[serde(rename = "Page.setInterceptFileChooserDialog")]
    InterceptFileChooser { enabled: bool },
    #[serde(rename = "Emulation.setEmulatedMedia")]
    EmulateMedia { features: [MediaFeature; 1] },
    #[serde(rename = "Emulation.setDeviceMetricsOverride")]
    SetSize {
        width: u32,
        height: u32,
        device_scale_factor: u32,
        mobile: bool,
    },
    #[serde(rename = "Emulation.setFocusEmulationEnabled")]
    SetFocus { enabled: bool },
    #[serde(rename = "Page.setWebLifecycleState")]
    SetLifecycle { state: Lifecycle },
    #[serde(rename = "Page.bringToFront")]
    BringToFront,
    #[serde(rename = "Page.navigate")]
    Navigate { url: String },
    #[serde(rename = "Runtime.evaluate")]
    Evaluate {
        expression: String,
        await_promise: bool,
        return_by_value: bool,
    },
    #[serde(rename = "Page.captureScreenshot")]
    CaptureScreenshot { format: &'static str, quality: u32 },
    #[serde(rename = "Page.startScreencast")]
    StartScreencast {
        format: &'static str,
        quality: u32,
        max_width: u32,
        max_height: u32,
    },
    #[serde(rename = "Page.stopScreencast")]
    StopScreencast,
    #[serde(rename = "Page.screencastFrameAck")]
    AcknowledgeFrame { session_id: i64 },
    #[serde(rename = "Page.handleJavaScriptDialog")]
    AnswerDialog { accept: bool },
    #[serde(rename = "DOM.setFileInputFiles")]
    SetInputFiles {
        files: Vec<PathBuf>,
        backend_node_id: i64,
    },
    #[serde(rename = "Input.dispatchDragEvent")]
    Drag {
        r#type: &'static str,
        x: f32,
        y: f32,
        data: DragData,
    },
    #[serde(rename = "Input.dispatchMouseEvent")]
    Mouse(MouseInput),
    #[serde(rename = "Input.dispatchKeyEvent")]
    Key(KeyInput),
    #[serde(rename = "Input.insertText")]
    InsertText { text: String },
    #[serde(rename = "Input.imeSetComposition")]
    ComposeText {
        text: String,
        selection_start: usize,
        selection_end: usize,
    },
}

#[derive(Serialize)]
pub(crate) struct MediaFeature {
    pub(super) name: &'static str,
    pub(super) value: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Lifecycle {
    Active,
    Frozen,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DragData {
    pub(super) items: [(); 0],
    pub(super) files: Vec<PathBuf>,
    pub(super) drag_operations_mask: u8,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MouseInput {
    pub(crate) r#type: MouseInputType,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) modifiers: u8,
    pub(crate) button: MouseInputButton,
    /// Bits of the buttons that are down.
    pub(crate) buttons: u8,
    pub(crate) click_count: usize,
    pub(crate) delta_x: f32,
    pub(crate) delta_y: f32,
}

#[derive(Default, Serialize)]
pub(crate) enum MouseInputType {
    #[default]
    #[serde(rename = "mouseMoved")]
    Moved,
    #[serde(rename = "mousePressed")]
    Pressed,
    #[serde(rename = "mouseReleased")]
    Released,
    #[serde(rename = "mouseWheel")]
    Wheel,
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MouseInputButton {
    #[default]
    None,
    Left,
    Right,
    Middle,
}

#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeyInput {
    pub(crate) r#type: KeyInputType,
    pub(crate) key: String,
    pub(crate) code: String,
    pub(crate) windows_virtual_key_code: u32,
    pub(crate) modifiers: u8,
    pub(crate) auto_repeat: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) text: Option<String>,
    pub(crate) commands: Vec<&'static str>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum KeyInputType {
    #[default]
    KeyDown,
    KeyUp,
}

/// The result of the command with this ID.
#[derive(Deserialize)]
pub(super) struct Reply {
    pub(super) id: u64,
    #[serde(default)]
    pub(super) result: Value,
    pub(super) error: Option<ReplyError>,
}

#[derive(Deserialize)]
pub(super) struct ReplyError {
    pub(super) message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Targets {
    pub(super) target_infos: Vec<Target>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Target {
    pub(super) target_id: String,
    pub(super) r#type: String,
    pub(super) url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreatedTarget {
    pub(super) target_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AttachedTab {
    pub(super) session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Navigated {
    pub(super) error_text: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Evaluated {
    pub(super) result: RemoteValue,
}

/// A failed promise has no value.
#[derive(Deserialize)]
pub(super) struct RemoteValue {
    #[serde(default)]
    pub(super) value: Value,
}

#[derive(Deserialize)]
pub(super) struct Screenshot {
    pub(super) data: String,
}

#[derive(Deserialize)]
#[serde(tag = "method", content = "params", rename_all_fields = "camelCase")]
pub(super) enum Event {
    #[serde(rename = "Page.screencastFrame")]
    Frame { data: String, session_id: i64 },
    #[serde(rename = "Page.frameNavigated")]
    Navigated { frame: PageFrame },
    #[serde(rename = "Page.fileChooserOpened")]
    FileChooser {
        mode: FileChooserMode,
        backend_node_id: i64,
    },
    #[serde(rename = "Page.javascriptDialogOpening")]
    Dialog { r#type: DialogType },
    #[serde(rename = "Runtime.executionContextCreated")]
    ContextCreated { context: ScriptContext },
    #[serde(rename = "Runtime.bindingCalled")]
    PageReport {
        payload: String,
        execution_context_id: i64,
    },
    #[serde(rename = "Inspector.targetCrashed")]
    Crashed {},
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PageFrame {
    /// Only frames inside the page have one.
    pub(super) parent_id: Option<String>,
    /// The address of a page that did not load.
    pub(super) unreachable_url: Option<String>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum FileChooserMode {
    SelectSingle,
    SelectMultiple,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum DialogType {
    Alert,
    Beforeunload,
    Confirm,
    Prompt,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScriptContext {
    pub(super) id: i64,
    pub(super) aux_data: ScriptContextPlace,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScriptContextPlace {
    pub(super) frame_id: String,
    pub(super) is_default: bool,
}

/// What `t3_code_page.js` tells the dashboard.
#[derive(Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub(super) enum PageReport {
    /// The user can use the page now.
    Usable,
    /// The CSS cursor under the pointer.
    Cursor(String),
    Copy(String),
    Open(String),
}
