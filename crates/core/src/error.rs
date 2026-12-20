use thiserror::Error;

pub type Result<T> = std::result::Result<T, BenchError>;

#[derive(Debug, Error)]
pub enum BenchError {
    #[error("媒体素材错误: {0}")]
    Media(String),

    #[error("推流器错误: {0}")]
    Publisher(String),

    #[error("连接或写入超时: {0}")]
    Timeout(String),

    #[error("任务已取消")]
    Cancelled,

    #[error("配置无效: {0}")]
    InvalidConfig(String),

    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
}
