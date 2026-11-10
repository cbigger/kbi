//! Periodic re-resolution of agents' permissions (ADR-0009 d12; Phase 3
//! plan section 1).
//!
//! Changes root makes with ordinary Linux tools produce no notification, so
//! every `policy_cache_ttl_secs` the kernel looks up each connected account
//! again. An account is one agent, however many connections it has
//! (ADR-0014 d6), so it is looked up once and every connection shares the
//! result. Phase 4's control socket and `kbi agent refresh` ask for one
//! account at once through the same path.

use std::collections::BTreeSet;

use super::agent::AgentState;
use super::{Output, Permissions, Router, TimerId};

impl Router {
    /// Accounts with resolved permissions.
    fn connected_accounts(&self) -> BTreeSet<u32> {
        self.agents
            .values()
            .filter(|a| a.state != AgentState::Resolving)
            .map(|a| a.peer.uid)
            .collect()
    }

    /// Start the refresh timer if it is not running.
    pub(super) fn arm_refresh(&mut self) {
        if self.refresh_armed {
            return;
        }
        self.refresh_armed = true;
        self.out.push(Output::StartTimer {
            timer: TimerId::PermissionRefresh,
            after: self.settings.permission_refresh,
        });
    }

    /// The refresh timer fired: look up every connected account once, and
    /// keep the timer running while any remain.
    pub(super) fn refresh_due(&mut self) {
        self.refresh_armed = false;
        let accounts = self.connected_accounts();
        if accounts.is_empty() {
            return;
        }
        for uid in accounts {
            self.request_refresh(uid);
        }
        self.arm_refresh();
    }

    /// Ask the driver to resolve `uid` again, unless a lookup is running.
    pub(super) fn request_refresh(&mut self, uid: u32) {
        if self.refreshing.insert(uid) {
            self.out.push(Output::RefreshPermissions { uid });
        }
    }

    /// A refresh finished. A failed lookup keeps the account's current
    /// permissions until the next cycle (Phase 3 plan, design call 3).
    pub(super) fn permissions_refreshed(&mut self, uid: u32, result: Result<Permissions, String>) {
        self.refreshing.remove(&uid);
        let Ok(permissions) = result else {
            return;
        };
        for agent in self.agents.values_mut() {
            if agent.peer.uid == uid && agent.state != AgentState::Resolving {
                agent.permissions = Some(permissions.clone());
            }
        }
    }
}
