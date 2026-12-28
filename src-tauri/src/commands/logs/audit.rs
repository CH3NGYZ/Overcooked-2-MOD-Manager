#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileDropResult {
    UpdateGate,
    NoConsumer,
    NoPath,
    Busy,
    UnsupportedType,
    Dispatched,
    ListenerFailed,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateStage {
    Idle,
    Checking,
    Current,
    CheckFailed,
    Downloading,
    StageFailed,
    Ready,
    Applying,
    OpeningWebsite,
    Handoff,
    SystemApplying,
    SystemReboot,
    RestartFailed,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DropFileType {
    Zip,
    Dll,
    Other,
    None,
}
