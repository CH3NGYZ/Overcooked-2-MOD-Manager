//! 共享配置与 IPC 模型；根只声明和导出，各领域保留唯一 serde 定义。

mod app;
mod chef_preview;
mod config;
mod data_provider;
mod developer;
mod diychef;
mod game;
mod levels;
mod maps;
mod mod_repositories;
mod mods;
mod network;
mod network_plan;
mod operations;
mod publish;
mod relations;
pub(crate) use relations::deserialize_map_id;
mod releases;
mod repositories;
pub use mod_repositories::{
    ModDownloadMode, ModRepositoryBinding, ModRepositoryBundle, ModRepositoryConfig,
    ModRepositoryExport, ModRepositoryPatch, ReplacedModRepository,
};

pub use app::{
    AppDistribution, AppUpdateChannelEvent, AppUpdateChannelStatus, AppUpdateCheckResult,
    AppUpdateInfo, AppUpdateInstallMode, AppUpdateInstallationStatus, AppUpdatePhaseEvent,
    AppUpdateReleaseNotes, DashboardData, LogFileEntry, RustLog,
};
pub use chef_preview::{ChefPreviewBounds, ChefPreviewMesh, ChefPreviewScene};
pub use config::{AppConfig, AuthConfig, LaunchConfig, PublicConfig, SettingsPatch, TokenPatch};
pub use data_provider::DataProvider;
pub(crate) use developer::is_developer_source;
pub use developer::{DeveloperSettings, DeveloperSource};
pub use diychef::{
    ChefChange, ChefDiagnostic, ChefDocumentRow, ChefDraft, ChefEditorOpen, ChefEditorSnapshot,
    ChefEntry, ChefHat, ChefItem, ChefReference, ChefSelection, ChefSource, ChefTarget,
    ChefValidation, HatReference, LocalModSnapshot,
};
pub use game::{BepInExInfo, DiyLevelInfo, GameConfig, GameInfo, GameRuntime, WinhttpState};
pub use levels::{
    LevelCompressionRecovery, LevelSetFlattenCandidate, LevelSetFlattenReport,
    LevelSetImportResult, LevelSetInfo, LevelSetLayout, LevelSetPlugin, LevelSetScanProgress,
    LevelSetZipProgress, MapInstallOrigin, StagedMapSource, ZipLevelSet, ZipLevelSetPlugin,
};
pub use maps::{
    AssetVersionEntry, MapFileConflict, MapInfo, MapRelationSnapshot, MapRelationSnapshots,
    MapReleaseProgress, MapRepositoryConfig, RequiredFramework,
};
pub use mods::{
    DllPluginInfo, DllRole, InstalledMod, InstalledModStatusLabel, ModNote, ModRecycleEntry,
    RepositoryIdentityMatch, UninstallLocalModResult,
};
#[cfg(test)]
pub use network::GitHubProxyManifest;
pub use network::{GitHubProxy, GitHubProxyConfig, NetworkConfig, ProxyMode};
pub use operations::{BepInExInstallResult, InstallConflict, OperationResult};
pub use publish::{
    MapPublishMetadata, PublishAsset, PublishAuthMode, PublishAuthPoll, PublishAuthState,
    PublishAuthorization, PublishCredentialConfig, PublishDeleteReleaseRequest, PublishProvider,
    PublishRelease, PublishRepository, PublishRepositoryList, PublishSaveRequest,
    PublishSessionCheck, PublishSessionOutcome, PublishTokens, PublishUploadProgress,
    PublishUploadRequest, PublishZipInspection,
};
pub(crate) use relations::{
    DEFAULT_CONFLICT_LOCATION, deserialize_relations, normalize_conflict_location,
    normalize_conflict_locations,
};
pub use relations::{
    DependencySyncResult, RelationKind, ReleaseRelationOverride, RepositoryRelation,
};
pub use releases::{
    ModRepositoryReleaseProgress, ModRepositoryReleaseSnapshot, ReleaseAsset, ReleaseInfo,
    ReleaseRefreshError, UpdateStatus,
};
pub use repositories::{
    AssetRule, AssetRuleType, AvatarRequest, Channel, CommunityDiscovery, CommunityMapRepository,
    ImportPreview, Provider, RepositorySource, RepositorySourceImportResult, StagedReleaseCache,
};

pub(crate) use maps::default_snapshot_schema_version;

pub use network_plan::{
    NetworkPlanSelection, PlanOverride, PlanReference, PlanStep, RepositoryKind, RouteOverride,
};
