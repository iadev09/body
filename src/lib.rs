//! Policy-managed body lifecycle primitives.
//!
//! `body` does not replace `http-body` or `http-body-util`.
//! It defines protocol-independent policy and lifecycle vocabulary around
//! payload bodies.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

/// The lifecycle state of a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyState {
    /// The body has been created but has not been read yet.
    Fresh,

    /// The body lifecycle has started, but the byte stream is not ready yet.
    Pending,

    /// The body is currently being read.
    Reading,

    /// The body is being drained after a decision was already made.
    Draining,

    /// The body has been fully consumed.
    Completed,

    /// The body was intentionally aborted.
    Aborted,
}

/// Policy for how a body should be handled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyPolicy {
    /// Maximum accepted body size in bytes.
    pub max_bytes: Option<u64>,

    /// What to do when the body exceeds the configured limit.
    pub overflow: OverflowPolicy,

    /// What to do when the body is dropped before completion.
    pub drop: DropPolicy,

    /// Whether draining is part of the lifecycle vocabulary for this body.
    pub drain: DrainPolicy,

    /// Whether the body may be replayed.
    pub replay: ReplayPolicy,

    /// What should happen around shutdown boundaries.
    pub shutdown: ShutdownPolicy,
}

/// Behavior when a body exceeds its configured size limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverflowPolicy {
    /// Reject immediately.
    Reject,

    /// Drain the remaining body before rejecting.
    DrainThenReject,

    /// Abort the body or connection boundary.
    Abort,
}

/// Behavior when a body is dropped before completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropPolicy {
    /// Do nothing special.
    Ignore,

    /// Attempt to drain the remaining body.
    Drain,

    /// Abort the body boundary.
    Abort,
}

/// Whether a body may be drained after a decision has already been made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainPolicy {
    /// Draining is not required by policy.
    Ignore,

    /// Draining is preferred when the protocol/runtime supports it.
    Prefer,

    /// Draining is required for correct lifecycle handling.
    Require,
}

/// Whether a body may be replayed after it has been read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayPolicy {
    /// The body is one-shot and must not be replayed.
    OneShot,

    /// The body may be replayed if an adapter can prove it is buffered.
    AllowBuffered,

    /// The body is expected to be replayable.
    RequireReplayable,
}

/// Behavior around graceful shutdown or cancellation boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownPolicy {
    /// Let the surrounding runtime decide how shutdown is handled.
    RuntimeDefault,

    /// Prefer finishing the current body before shutdown completes.
    Finish,

    /// Prefer draining the body before shutdown completes.
    Drain,

    /// Abort the body at the shutdown boundary.
    Abort,
}

/// A protocol-independent decision produced by body policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyDecision {
    /// Continue reading the body.
    Continue,

    /// Reject the body immediately.
    Reject,

    /// Drain the remaining body before rejecting it.
    DrainThenReject,

    /// Abort the body boundary.
    Abort,
}

/// A body wrapped with explicit lifecycle policy.
#[derive(Debug)]
pub struct BodyGuard<B> {
    inner: B,
    policy: BodyPolicy,
    state: BodyState,
    bytes_seen: u64,
}

impl<B> BodyGuard<B> {
    /// Create a new guarded body.
    pub fn new(inner: B) -> Self {
        Self::with_policy(inner, BodyPolicy::default())
    }

    /// Create a new guarded body with an explicit policy.
    pub fn with_policy(inner: B, policy: BodyPolicy) -> Self {
        Self {
            inner,
            policy,
            state: BodyState::Fresh,
            bytes_seen: 0,
        }
    }

    /// Set the maximum accepted body size in bytes.
    #[must_use]
    pub fn max_bytes(mut self, bytes: u64) -> Self {
        self.policy.max_bytes = Some(bytes);
        self
    }

    /// Set overflow behavior.
    #[must_use]
    pub fn overflow(mut self, policy: OverflowPolicy) -> Self {
        self.policy.overflow = policy;
        self
    }

    /// Set drop behavior.
    #[must_use]
    pub fn drop_policy(mut self, policy: DropPolicy) -> Self {
        self.policy.drop = policy;
        self
    }

    /// Set drain behavior.
    #[must_use]
    pub fn drain_policy(mut self, policy: DrainPolicy) -> Self {
        self.policy.drain = policy;
        self
    }

    /// Set replay behavior.
    #[must_use]
    pub fn replay_policy(mut self, policy: ReplayPolicy) -> Self {
        self.policy.replay = policy;
        self
    }

    /// Set shutdown behavior.
    #[must_use]
    pub fn shutdown_policy(mut self, policy: ShutdownPolicy) -> Self {
        self.policy.shutdown = policy;
        self
    }

    /// Return the current lifecycle state.
    pub fn state(&self) -> BodyState {
        self.state
    }

    /// Return the configured policy.
    pub fn policy(&self) -> &BodyPolicy {
        &self.policy
    }

    /// Return the number of bytes observed through this guard.
    pub fn bytes_seen(&self) -> u64 {
        self.bytes_seen
    }

    /// Mark the body as waiting for an underlying body or stream to become ready.
    pub fn mark_pending(&mut self) {
        if matches!(self.state, BodyState::Fresh) {
            self.state = BodyState::Pending;
        }
    }

    /// Mark the body as currently being read.
    pub fn mark_reading(&mut self) {
        if matches!(self.state, BodyState::Fresh | BodyState::Pending) {
            self.state = BodyState::Reading;
        }
    }

    /// Mark the body as draining.
    pub fn mark_draining(&mut self) {
        if !matches!(self.state, BodyState::Completed | BodyState::Aborted) {
            self.state = BodyState::Draining;
        }
    }

    /// Mark the body as completed.
    pub fn mark_completed(&mut self) {
        self.state = BodyState::Completed;
    }

    /// Mark the body as aborted.
    pub fn mark_aborted(&mut self) {
        self.state = BodyState::Aborted;
    }

    /// Record newly observed bytes and return the policy decision.
    pub fn observe_bytes(&mut self, bytes: u64) -> BodyDecision {
        self.mark_reading();
        self.bytes_seen = self.bytes_seen.saturating_add(bytes);

        match self.policy.max_bytes {
            Some(max_bytes) if self.bytes_seen > max_bytes => match self.policy.overflow {
                OverflowPolicy::Reject => BodyDecision::Reject,
                OverflowPolicy::DrainThenReject => {
                    self.mark_draining();
                    BodyDecision::DrainThenReject
                }
                OverflowPolicy::Abort => {
                    self.mark_aborted();
                    BodyDecision::Abort
                }
            },
            _ => BodyDecision::Continue,
        }
    }

    /// Consume the guard and return the inner body.
    pub fn into_inner(self) -> B {
        self.inner
    }
}

impl Default for BodyPolicy {
    fn default() -> Self {
        Self {
            max_bytes: None,
            overflow: OverflowPolicy::Reject,
            drop: DropPolicy::Ignore,
            drain: DrainPolicy::Ignore,
            replay: ReplayPolicy::OneShot,
            shutdown: ShutdownPolicy::RuntimeDefault,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_starts_fresh() {
        let guard = BodyGuard::new(());

        assert_eq!(guard.state(), BodyState::Fresh);
        assert_eq!(guard.bytes_seen(), 0);
        assert_eq!(guard.policy(), &BodyPolicy::default());
    }

    #[test]
    fn observe_bytes_tracks_reading_state() {
        let mut guard = BodyGuard::new(());

        assert_eq!(guard.observe_bytes(4), BodyDecision::Continue);
        assert_eq!(guard.state(), BodyState::Reading);
        assert_eq!(guard.bytes_seen(), 4);
    }

    #[test]
    fn max_bytes_rejects_when_limit_is_exceeded() {
        let mut guard = BodyGuard::new(()).max_bytes(4);

        assert_eq!(guard.observe_bytes(4), BodyDecision::Continue);
        assert_eq!(guard.observe_bytes(1), BodyDecision::Reject);
        assert_eq!(guard.state(), BodyState::Reading);
    }

    #[test]
    fn overflow_can_move_to_draining() {
        let mut guard = BodyGuard::new(())
            .max_bytes(4)
            .overflow(OverflowPolicy::DrainThenReject);

        assert_eq!(guard.observe_bytes(5), BodyDecision::DrainThenReject);
        assert_eq!(guard.state(), BodyState::Draining);
    }

    #[test]
    fn overflow_can_abort() {
        let mut guard = BodyGuard::new(())
            .max_bytes(4)
            .overflow(OverflowPolicy::Abort);

        assert_eq!(guard.observe_bytes(5), BodyDecision::Abort);
        assert_eq!(guard.state(), BodyState::Aborted);
    }
}
