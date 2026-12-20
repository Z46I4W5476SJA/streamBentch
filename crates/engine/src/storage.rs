/// 压测历史记录持久化占位（后续接入 SQLite / rusqlite）
pub struct HistoryStorage;

impl HistoryStorage {
    pub fn new() -> Self {
        Self
    }
}

impl Default for HistoryStorage {
    fn default() -> Self {
        Self::new()
    }
}
