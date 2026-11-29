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
