mod token;

use self::token::Token;
use crate::elevation::raw;
use std::{io, os::windows::io::OwnedHandle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PermissionRoute {
    User,
    Administrator,
    Unsupported,
}

pub(super) fn permission_route() -> io::Result<PermissionRoute> {
    Ok(Token::current()?.identity()?.route())
}

pub(super) fn current_account() -> io::Result<String> {
    Ok(Token::current()?.identity()?.sid)
}

pub(super) fn owner_route(owner: &OwnedHandle) -> io::Result<PermissionRoute> {
    let current = Token::current()?.identity()?;
    let owner = Token::of(raw(owner))?.identity()?;
    if owner.route() != PermissionRoute::Unsupported && current.same_interactive_user(&owner) {
        Ok(owner.route())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The update process does not match the original account, session or permissions",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use token::Identity;

    #[test]
    fn elevated_token_needs_no_desktop_but_still_requires_an_interactive_session() {
        let mut owner = Identity {
            sid: "S-1-5-21-123".into(),
            session: 1,
            integrity: 0x3000,
            elevated: true,
            administrator_group: true,
            ui_access: false,
        };
        assert_eq!(owner.route(), PermissionRoute::Administrator);
        owner.session = 0;
        assert_eq!(owner.route(), PermissionRoute::Unsupported);
        owner.session = 2;
        owner.ui_access = true;
        assert_eq!(owner.route(), PermissionRoute::Unsupported);
    }

    #[test]
    fn an_ordinary_handoff_cannot_switch_session_or_account() {
        let ordinary = || Identity {
            sid: "S-1-5-21-123".into(),
            session: 1,
            integrity: 0x2000,
            elevated: false,
            administrator_group: false,
            ui_access: false,
        };
        let owner = ordinary();
        let mut relay = ordinary();
        assert_eq!(owner.route(), PermissionRoute::User);
        assert!(owner.same_interactive_user(&relay));
        relay.session = 2;
        assert!(!owner.same_interactive_user(&relay));
        relay.session = 1;
        relay.sid = "S-1-5-21-456".into();
        assert!(!owner.same_interactive_user(&relay));
    }
}

impl token::Identity {
    fn route(&self) -> PermissionRoute {
        if self.ordinary() {
            PermissionRoute::User
        } else if self.administrator() {
            PermissionRoute::Administrator
        } else {
            PermissionRoute::Unsupported
        }
    }
}
