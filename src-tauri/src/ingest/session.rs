//! Which collector the app is connected to, and who may still be using it.

use tokio_util::sync::CancellationToken;

use super::client::GlowrootClient;

/// One connection to a collector. `token` lives as long as the connection:
/// every run started on it gets a child of this token, so ending the session
/// stops them all without anyone keeping a list.
#[derive(Debug, Clone)]
pub struct Session {
    pub client: GlowrootClient,
    pub token: CancellationToken,
}

impl Session {
    pub fn new(client: GlowrootClient, token: CancellationToken) -> Self {
        Self { client, token }
    }

    pub fn end(&self) {
        self.token.cancel();
    }
}

/// The run holding the single run slot. Its id is unknown until the run is
/// registered in the database.
#[derive(Debug)]
struct ActiveRun {
    id: Option<u64>,
    token: CancellationToken,
}

/// The Glowroot part of the app state. Only ever locked briefly, never across
/// an `.await`.
#[derive(Debug, Default)]
pub struct GlowrootState {
    session: Option<Session>,
    connecting: Option<CancellationToken>,
    run: Option<ActiveRun>,
}

impl GlowrootState {
    pub fn session(&self) -> Option<Session> {
        self.session.clone()
    }

    /// Start a connect attempt: whichever one is still in flight is cancelled,
    /// so the latest attempt wins. The returned token becomes the session
    /// token if the attempt succeeds.
    pub fn begin_connect(&mut self) -> CancellationToken {
        if let Some(previous) = self.connecting.take() {
            previous.cancel();
        }
        let token = CancellationToken::new();
        self.connecting = Some(token.clone());
        token
    }

    /// Make a connected session current and end the one it replaces. Returns
    /// false, and changes nothing, when a newer attempt or a disconnect
    /// cancelled this one while it was finishing.
    pub fn finish_connect(&mut self, session: Session) -> bool {
        if session.token.is_cancelled() {
            return false;
        }
        self.connecting = None;
        if let Some(previous) = self.session.replace(session) {
            previous.end();
        }
        true
    }

    /// Claim the one run slot, or say why not. The run's token is a child of
    /// the session's, so ending the session cancels the run.
    pub fn reserve_run(&mut self, session: &Session) -> Result<CancellationToken, &'static str> {
        if self.run.is_some() {
            return Err("A run is already in progress");
        }
        let token = session.token.child_token();
        self.run = Some(ActiveRun {
            id: None,
            token: token.clone(),
        });
        Ok(token)
    }

    pub fn set_run_id(&mut self, id: u64) {
        if let Some(run) = &mut self.run {
            run.id = Some(id);
        }
    }

    /// Ask the run with this id to stop. Unknown or finished ids are fine.
    pub fn cancel_run(&self, id: u64) {
        if let Some(run) = self.run.as_ref().filter(|run| run.id == Some(id)) {
            run.token.cancel();
        }
    }

    /// Free the run slot, once the run has finished flushing.
    pub fn end_run(&mut self) {
        self.run = None;
    }

    pub fn has_run(&self) -> bool {
        self.run.is_some()
    }

    /// Drop the session and cancel everything running on it, including a
    /// connect attempt still in flight.
    pub fn disconnect(&mut self) -> Option<Session> {
        if let Some(attempt) = self.connecting.take() {
            attempt.cancel();
        }
        let session = self.session.take();
        if let Some(session) = &session {
            session.end();
        }
        session
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::Url;

    fn session(token: CancellationToken) -> Session {
        let client = GlowrootClient::new(Url::parse("http://localhost:1").unwrap()).unwrap();
        Session::new(client, token)
    }

    #[test]
    fn a_newer_attempt_cancels_the_one_in_flight() {
        let mut state = GlowrootState::default();
        let first = state.begin_connect();
        let second = state.begin_connect();
        assert!(first.is_cancelled());
        assert!(!second.is_cancelled());
    }

    #[test]
    fn a_superseded_attempt_cannot_become_the_session() {
        let mut state = GlowrootState::default();
        let first = state.begin_connect();
        let _second = state.begin_connect();
        assert!(!state.finish_connect(session(first)));
        assert!(state.session().is_none());
    }

    #[test]
    fn replacing_a_session_ends_the_old_one() {
        let mut state = GlowrootState::default();
        let old = state.begin_connect();
        assert!(state.finish_connect(session(old.clone())));
        let new = state.begin_connect();
        assert!(state.finish_connect(session(new.clone())));
        assert!(old.is_cancelled());
        assert!(!new.is_cancelled());
    }

    #[test]
    fn a_run_token_stops_when_its_session_does() {
        let mut state = GlowrootState::default();
        let token = state.begin_connect();
        assert!(state.finish_connect(session(token.clone())));
        let run = token.child_token();
        state.disconnect();
        assert!(run.is_cancelled());
        assert!(state.session().is_none());
    }

    #[test]
    fn only_one_run_at_a_time_and_a_cancel_reaches_only_its_own() {
        let mut state = GlowrootState::default();
        let token = state.begin_connect();
        let session = session(token);
        assert!(state.finish_connect(session.clone()));

        let run = state.reserve_run(&session).unwrap();
        assert_eq!(
            state.reserve_run(&session).unwrap_err(),
            "A run is already in progress"
        );
        state.set_run_id(7);
        state.cancel_run(8);
        assert!(!run.is_cancelled());
        state.cancel_run(7);
        assert!(run.is_cancelled());

        state.end_run();
        assert!(!state.has_run());
        assert!(state.reserve_run(&session).is_ok());
    }

    #[test]
    fn disconnect_cancels_a_connect_in_flight() {
        let mut state = GlowrootState::default();
        let attempt = state.begin_connect();
        state.disconnect();
        assert!(attempt.is_cancelled());
    }
}
