//! Resolve the bot's own Discord user ID from the existing installation token.

use std::future::Future;

use std::num::NonZeroU64 as UserId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityError {
    NotBot,
    Unavailable,
}

/// `lookup` returns `(user id, is_bot)`; errors are deliberately opaque so a
/// token never appears in a message.
pub async fn resolve_bot_id<F, Fut>(lookup: F) -> Result<UserId, IdentityError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<(UserId, bool), ()>>,
{
    match lookup().await {
        Ok((id, true)) => Ok(id),
        Ok((_, false)) => Err(IdentityError::NotBot),
        Err(()) => Err(IdentityError::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accepts_a_bot_identity() {
        let id = UserId::new(123456789012345678).unwrap();
        assert_eq!(resolve_bot_id(|| async { Ok((id, true)) }).await, Ok(id));
    }

    #[tokio::test]
    async fn rejects_a_user_token() {
        assert_eq!(
            resolve_bot_id(|| async { Ok((UserId::MIN, false)) }).await,
            Err(IdentityError::NotBot)
        );
    }

    #[tokio::test]
    async fn reports_an_unavailable_lookup() {
        assert_eq!(
            resolve_bot_id(|| async { Err(()) }).await,
            Err(IdentityError::Unavailable)
        );
    }
}
