//! Database tools for the Database view: saved data sources, connections,
//! statement execution and catalog introspection, for PostgreSQL, MongoDB,
//! SQLite and Redis.
//! UI-independent; all work runs on the shared tokio runtime ([`runtime`]).

pub mod analysis;
pub mod conn;
pub mod consoles;
pub mod discover;
pub mod edit;
pub mod export;
pub mod format;
pub mod history;
pub mod introspect;
pub mod lexer;
pub mod mongo;
pub mod params;
pub mod plan;
pub mod redis;
pub mod runtime;
pub mod source;
pub mod split;
pub mod sqlite;
pub mod tunnel;

pub use conn::{Connection, DbError, PgConnection, QueryResult, ResultColumn};
pub use consoles::ConsoleStore;
pub use export::{copy_rows, format_rows, ColumnKind, ExportFormat, ExportOptions};
pub use history::{HistoryEntry, HistoryStore};
pub use introspect::{
    CatalogEntry, ColumnInfo, ConstraintInfo, IndexInfo, RoutineInfo, RoutineKind, SchemaObjects,
    SequenceInfo, TableDetails, TableInfo, TableKind, TriggerInfo,
};
pub use plan::{Plan, PlanNode, PlanRow};
pub use source::{
    AgentAccess, DataSource, DataSourceStore, DbColor, DbKind, KeyGroup, McpAccess, Tunnel,
    TunnelKind,
};
