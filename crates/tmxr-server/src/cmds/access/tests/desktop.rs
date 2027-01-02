//! Which client's environment names the desktop a copy goes to.

use std::time::{
    Duration,
    Instant,
};

use super::{
    ATTACHED,
    BOTH,
    Fixture,
    WRITER,
    fixture,
};
use crate::model::ClientId;

/// [`fixture`] with each attached client's environment naming its own
/// display, the read-only one to be typed in last.
fn desktops() -> Fixture {
    let mut f = fixture();
    let start = Instant::now();
    for (id, display, secs) in [(WRITER, ":writer", 1), (ATTACHED, ":viewer", 2)] {
        let client = f.srv.clients.get_mut(&id).unwrap();
        client.hello.as_mut().unwrap().env = vec![("DISPLAY".into(), display.into())];
        client.att.as_mut().unwrap().last_input = start + Duration::from_secs(secs);
    }
    f
}

fn display(f: &Fixture, named: Option<ClientId>) -> Option<&str> {
    let env = f.srv.desktop_env(named)?;
    env.iter()
        .find(|(name, _)| name == "DISPLAY")
        .map(|(_, value)| value.as_str())
}

#[test]
fn a_copy_takes_its_desktop_from_the_named_or_last_typed_in_client_that_can_write() {
    let f = desktops();
    assert_eq!(display(&f, None), Some(":viewer"));
    assert_eq!(display(&f, Some(WRITER)), Some(":writer"));
    for how in BOTH {
        let mut f = desktops();
        f.read_only(how, ATTACHED);
        assert_eq!(display(&f, None), Some(":writer"), "{how:?}");
        assert_eq!(display(&f, Some(ATTACHED)), Some(":writer"), "{how:?}");
    }
}

#[test]
fn a_copy_with_only_read_only_clients_takes_no_clients_desktop() {
    for how in BOTH {
        let mut f = desktops();
        f.read_only(how, ATTACHED);
        f.read_only(how, WRITER);
        assert_eq!(f.srv.desktop_env(None), None, "{how:?}");
        assert_eq!(f.srv.desktop_env(Some(ATTACHED)), None, "{how:?}");
    }
}
