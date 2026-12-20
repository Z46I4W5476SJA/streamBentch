use sb_core::DashboardSnapshot;

/// 压测报告导出（支持 JSON / Markdown 等格式）
pub fn export_json(snapshot: &DashboardSnapshot) -> sb_core::Result<String> {
    serde_json::to_string_pretty(snapshot)
        .map_err(|e| sb_core::BenchError::InvalidConfig(e.to_string()))
}
