//! Clients connected to a server's socket before it is bound again.

use std::sync::mpsc::{
    Receiver,
    channel,
};
use std::time::Duration;

use tmxr_proto::ServerMsg;
use tmxr_proto::codec::read_msg;
use tmxr_proto::socket::{
    Access,
    Endpoint,
};

use crate::model::ClientId;
use crate::server::{
    Event,
    Server,
};

/// Long past any connection, short of hanging the suite.
const WAIT: Duration = Duration::from_secs(10);

/// An endpoint of its own under `dir`.
fn endpoint(dir: &std::path::Path, name: &str) -> Endpoint {
    #[cfg(unix)]
    let path = dir.join(name);
    #[cfg(windows)]
    let path = {
        let _ = dir;
        std::path::PathBuf::from(format!(r"\\.\pipe\tmxr-test-{name}-{}", std::process::id()))
    };
    Endpoint::resolve(Some(&path), None).unwrap()
}

/// Give the server events until it has taken a connection: its id.
fn taken(srv: &mut Server, events: &Receiver<Event>) -> ClientId {
    loop {
        let event = events.recv_timeout(WAIT).expect("no connection arrived");
        let id = match event {
            Event::Connected { id, .. } => Some(id),
            _ => None,
        };
        srv.handle_event(event);
        if let Some(id) = id {
            return id;
        }
    }
}

#[test]
fn a_client_keeps_its_id_and_rights_once_the_socket_is_bound_again() {
    let dir = tempfile::tempdir().unwrap();
    let first_socket = endpoint(dir.path(), "first");
    let (events_tx, events) = channel();
    let mut srv = Server::new(
        first_socket.clone(),
        tmxr_config::defaults(),
        None,
        events_tx,
    );
    srv.owner = crate::access::current_user().unwrap();
    let listener = srv.endpoint.listen(Access::Owner).unwrap();
    srv.spawn_accept(listener).unwrap();
    let first = first_socket.connect().unwrap();
    let id = taken(&mut srv, &events);
    srv.set_attach_read_only(id, true);

    // As SIGUSR1 does; Windows has no such signal, so a second listener
    // stands for the one it binds.
    #[cfg(unix)]
    let again = {
        srv.rebind();
        first_socket
    };
    #[cfg(windows)]
    let again = {
        let second = endpoint(dir.path(), "second");
        let listener = second.listen(Access::Owner).unwrap();
        srv.spawn_accept(listener).unwrap();
        second
    };
    let mut others = Vec::new();
    for _ in 0..3 {
        let stream = again.connect().unwrap();
        let other = taken(&mut srv, &events);
        assert_ne!(other, id);
        others.push(stream);
    }

    assert_eq!(srv.clients.len(), 4);
    assert!(srv.clients[&id].read_only());
    // Its queue is still the one to its own connection.
    srv.send(id, ServerMsg::Suspend);
    let got = read_msg::<_, ServerMsg>(&mut &first).unwrap();
    assert_eq!(got, Some(ServerMsg::Suspend));
}
