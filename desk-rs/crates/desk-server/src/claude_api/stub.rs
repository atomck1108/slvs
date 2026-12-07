use super::*;

/// Заглушка: сессий нет, всё, что запускает Claude, отвечает 501.
#[derive(Debug, Default)]
pub struct StubBackend;

#[async_trait]
impl ClaudeBackend for StubBackend {
    async fn create_session(&self, _request: CreateSession) -> ClaudeResult<SessionState> {
        Err(ClaudeError::NotImplemented)
    }
    fn session(&self, _id: &str) -> Option<SessionState> {
        None
    }
    fn subscribe(&self, _id: &str) -> ClaudeResult<SessionEvents> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn send(&self, _id: &str, _message: OutgoingMessage) -> ClaudeResult<()> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn answer(&self, _id: &str, _request_id: &str, _answer: PermissionAnswer) -> ClaudeResult<()> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn interrupt(&self, _id: &str) -> ClaudeResult<()> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn set_mode(&self, _id: &str, _mode: PermissionMode) -> ClaudeResult<()> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn close_session(&self, _id: &str) {}
    async fn close_all(&self) {}
    fn active_sessions(&self, _project_id: Option<&str>, _task: TaskFilter<'_>) -> Vec<SessionState> {
        Vec::new()
    }
    async fn load_history(&self, _sdk_session_id: &str, _cwd: &str) -> ClaudeResult<Vec<ChatItem>> {
        Err(ClaudeError::NotImplemented)
    }
    fn stored_sessions(&self, _project_id: &str, _task_key: Option<&str>) -> Vec<StoredSession> {
        Vec::new()
    }
    fn find_stored_session(&self, _sdk_session_id: &str) -> Option<StoredSession> {
        None
    }
    fn stored_session_count(&self, _project_id: &str, _task_key: &str) -> usize {
        0
    }
}
