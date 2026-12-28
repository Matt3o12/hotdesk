//! Finds out where a new connection belongs.

use std::{
    io,
    mem::MaybeUninit,
    net::TcpStream,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{Arc, OnceLock},
    thread::Builder,
    time::{Duration, Instant},
};

use hotdesk_chunks::{Reader, pass_on_until};
use hotdesk_names::{Page, Request, read};
use socket2::SockRef;

use crate::{
    Inner, Refusal, STACK,
    connections::{Connection, Connections, before_close},
    shared::wait,
    waiting::{Place, State, Ticket},
};

/// Clients that speak first usually do it at once. In some protocols, such as those of databases, the server does.
const GRACE: Duration = Duration::from_millis(10);

/// How long a silent client may take if nothing listens in the VM. It could still ask for another session.
const DOUBT: Duration = Duration::from_secs(1);

/// The same if only names lead anywhere. Browsers open connections in advance.
const MAX_SILENCE: Duration = Duration::from_secs(60);

/// How long a request with a name may wait for a place in its session
const MAX_FULL: Duration = Duration::from_secs(3);

const NOT_FOUND: &str = "404 Not Found";

const UNAVAILABLE: &str = "503 Service Unavailable";

/// What to do with the connections to one port of the host
pub struct Welcome {
    pub inner: Arc<Inner>,
    /// Of the host
    pub port: u16,
    /// The port of the VM that gets everything without a name. Nothing if that belonged to another session.
    pub vm: Option<u16>,
    /// The ID of that other session. It can have opened the port again.
    pub owner: OnceLock<String>,
    pub connections: Arc<Connections>,
}

impl Welcome {
    /// Does everything in a thread of its own.
    pub fn start(self: &Arc<Self>, client: TcpStream) {
        let this = Arc::clone(self);
        let client = Arc::new(client);
        let ticket = self.inner.waiting.enter(&client);
        // If there cannot be another thread, this closes the connection.
        let _ = Builder::new().stack_size(STACK).spawn(move || {
            // If this fails, there is nobody to tell it.
            let _ = this.handle(client, ticket);
        });
    }

    fn handle(&self, client: Arc<TcpStream>, ticket: Ticket) -> io::Result<()> {
        let Some(connection) = prepare(client, &self.connections)? else {
            return Ok(());
        };
        let Some((request, tunnel)) = self.look(&connection, &ticket)? else {
            return Ok(());
        };
        let name = match (request, self.vm) {
            (Request::Session(name), _) => name,
            (Request::Names, _) => {
                let reason = "these are the names of the running sessions";
                return self.answer(&connection, &ticket, "200 OK", reason, true);
            }
            (Request::Unclear, _) => {
                let reason = "this request does not say clearly which session it means";
                return self.answer(&connection, &ticket, "400 Bad Request", reason, false);
            }
            (Request::Local | Request::Foreign | Request::Other, Some(vm)) => {
                return self.serve(&connection, ticket, tunnel, vm, None);
            }
            (request, None) => return self.serve_without_name(&connection, &ticket, &request),
        };
        if name == self.inner.name {
            let port = self.inner.find(self.port);
            if let Some(port) = port.filter(|port| !port.exclusive) {
                // It ends with that port, and not with this one.
                let other = connection.release().and_then(|c| port.connections.add(c));
                drop(port);
                // It may lead to another port of the VM.
                let tunnel = tunnel.filter(|_| self.vm == Some(self.port));
                return match other {
                    Some(other) => self.serve(&other, ticket, tunnel, self.port, Some(MAX_FULL)),
                    None => Ok(()),
                };
            }
            if let Some(vm) = self.vm {
                return self.serve(&connection, ticket, tunnel, vm, Some(MAX_FULL));
            }
        }
        drop(tunnel);
        // From now on, it has nothing to do with our port.
        let Some(client) = connection.release() else {
            return Ok(());
        };
        let others = &self.inner.others;
        let hand_over = || others.hand_over(&name, self.port, client.as_fd());
        let (status, reason) = match pass(&ticket, &name, hand_over) {
            Ok(()) => return Ok(()),
            Err(Refusal::Missing(reason)) => (NOT_FOUND, reason),
            Err(Refusal::Unavailable(reason) | Refusal::Full(reason)) => (UNAVAILABLE, reason),
        };
        self.page(&client, &ticket, status, &reason, true)
    }

    /// For our own VM. As long as there is no place, this waits, at most for this time.
    fn serve(
        &self,
        connection: &Connection,
        ticket: Ticket,
        tunnel: Option<UnixStream>,
        vm: u16,
        limit: Option<Duration>,
    ) -> io::Result<()> {
        if !ticket.set(State::Queued) {
            return Ok(());
        }
        let start = Instant::now();
        let has_time = || limit.is_none_or(|limit| start.elapsed() < limit);
        let goes_on = || has_time() && !connection.is_over() && !ticket.is_over();
        match self.inner.places.wait(goes_on) {
            // It could have been broken off just now.
            Some(place) if ticket.set(State::Queued) => {
                drop(ticket);
                self.inner.pass_on(connection, tunnel, vm, &place)
            }
            Some(_) => Ok(()),
            None if has_time() => Ok(()),
            None => {
                let reason = full(&self.inner.name);
                self.answer(connection, &ticket, UNAVAILABLE, &reason, true)
            }
        }
    }

    /// Our session only has its name here. If the one that had the port is there again, this is for that one.
    fn serve_without_name(
        &self,
        connection: &Connection,
        ticket: &Ticket,
        request: &Request,
    ) -> io::Result<()> {
        let refusal = match self.give_back(connection, ticket) {
            Ok(()) => return Ok(()),
            Err(refusal) => refusal,
        };
        let (status, reason, has_links) = match (request, &refusal) {
            (Request::Local, Refusal::Missing(_)) => (
                NOT_FOUND,
                "no session has this port at the moment. Others only have a name here",
                true,
            ),
            (Request::Local, Refusal::Unavailable(reason) | Refusal::Full(reason)) => {
                (UNAVAILABLE, &**reason, true)
            }
            (Request::Foreign, _) => (
                "421 Misdirected Request",
                "nothing has this name here",
                false,
            ),
            _ => return Ok(()),
        };
        self.answer(connection, ticket, status, reason, has_links)
    }

    fn give_back(&self, connection: &Connection, ticket: &Ticket) -> Result<(), Refusal> {
        let missing = || Refusal::Missing(String::new());
        let owner = self.owner.get().ok_or_else(missing)?;
        let client = connection.client().ok_or_else(missing)?;
        let others = &self.inner.others;
        let give_back = || others.give_back(owner, self.port, client.as_fd());
        pass(ticket, owner, give_back)?;
        // Closing our port does not end it any more.
        connection.release();
        Ok(())
    }

    /// Finds out what the client wants. If it says nothing, that can depend on the server, so this can also return a
    /// tunnel to our own port of the VM. Returns nothing if there is nothing more to do.
    fn look(
        &self,
        connection: &Connection,
        ticket: &Ticket,
    ) -> io::Result<Option<(Request, Option<UnixStream>)>> {
        // Nobody can end a connection as long as we have the client, unless we are waiting for it.
        let is_silent = |limit| -> io::Result<bool> {
            match connection.client() {
                Some(client) => Ok(!wait(&[client.as_fd()], Some(limit))?.contains(&true)),
                None => Ok(false),
            }
        };
        let mut tunnel = None;
        if is_silent(GRACE)? {
            if !ticket.set(State::Silent) {
                return Ok(None);
            }
            match self.vm.map(|vm| self.inner.open(vm)) {
                Some(Ok(new)) => {
                    let Some(client) = connection.client() else {
                        return Ok(None);
                    };
                    let ready = wait(&[client.as_fd(), new.as_fd()], None)?;
                    if ready.first() == Some(&true) {
                        tunnel = Some(new);
                    } else if !is_cut_off(&new) {
                        return Ok(Some((Request::Other, Some(new))));
                    } else if is_silent(DOUBT)? {
                        return Ok(None);
                    }
                }
                Some(Err(_)) if is_silent(DOUBT)? => return Ok(None),
                None if self.give_back(connection, ticket).is_ok() => return Ok(None),
                None if !ticket.set(State::Silent) || is_silent(MAX_SILENCE)? => return Ok(None),
                _ => {}
            }
        }
        let Some(client) = connection.client() else {
            return Ok(None);
        };
        if !ticket.set(State::Reading) {
            return Ok(None);
        }
        let is_over = || connection.is_over() || ticket.is_over();
        let request = read(&client, || !is_over())?;
        Ok((!is_over()).then_some((request, tunnel)))
    }

    fn answer(
        &self,
        connection: &Connection,
        ticket: &Ticket,
        status: &'static str,
        reason: &str,
        has_links: bool,
    ) -> io::Result<()> {
        match connection.client() {
            Some(client) => self.page(&client, ticket, status, reason, has_links),
            None => Ok(()),
        }
    }

    fn page(
        &self,
        client: &TcpStream,
        ticket: &Ticket,
        status: &'static str,
        reason: &str,
        has_links: bool,
    ) -> io::Result<()> {
        // The client can take its time, but not the place of another one.
        if !ticket.set(State::Silent) {
            return Ok(());
        }
        let links = if has_links {
            self.inner.others.addresses()
        } else {
            Vec::new()
        };
        SockRef::from(client).set_linger(None)?;
        let reason = reason.to_owned();
        let page = Page {
            status,
            reason,
            links,
        };
        page.send(client)
    }
}

/// Asks another session to take a connection. If that one has no place, tries again for a short time.
fn pass(
    ticket: &Ticket,
    session: &str,
    ask: impl Fn() -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    let mut last = None;
    let answer = ticket.pass(session, MAX_FULL, || match ask() {
        Err(refusal @ Refusal::Full(_)) => {
            last = Some(refusal);
            None
        }
        answer => Some(answer),
    });
    answer.unwrap_or_else(|| {
        let reason = "the session has too many connections, or does not answer".to_owned();
        Err(last.unwrap_or(Refusal::Unavailable(reason)))
    })
}

/// Whether the tunnel has ended without a word, not even about its end. Then the VM is gone, and the client can still ask
/// for another session.
fn is_cut_off(tunnel: &UnixStream) -> bool {
    let length = SockRef::from(tunnel).peek(&mut [MaybeUninit::uninit()]);
    !matches!(length, Ok(1..))
}

fn full(name: &str) -> String {
    format!("the session '{name}' has too many connections")
}

/// Returns nothing if the port is already closed.
fn prepare(
    client: Arc<TcpStream>,
    connections: &Connections,
) -> io::Result<Option<Arc<Connection>>> {
    // macOS copies this from the listener.
    client.set_nonblocking(false)?;
    // Until there is a way into a VM, the client sees a reset whenever this ends, also if the port is closed in the
    // meantime. An empty answer would look as if a program had sent it.
    let _ = SockRef::from(&*client).set_linger(Some(Duration::ZERO));
    Ok(connections.add(client))
}

impl Inner {
    fn open(&self, vm: u16) -> io::Result<UnixStream> {
        self.tunnels.open((self.connect)()?, vm)
    }

    /// Uses the tunnel if there already is one.
    fn pass_on(
        &self,
        connection: &Connection,
        tunnel: Option<UnixStream>,
        vm: u16,
        _place: &Place,
    ) -> io::Result<()> {
        let tunnel = match tunnel {
            Some(tunnel) => tunnel,
            None => self.open(vm)?,
        };
        if let Some(client) = connection.client() {
            let _ = SockRef::from(&*client).set_linger(None);
            let _ = pass_on_until(&client, &tunnel, Reader::new(&tunnel), &connection.breaker);
            before_close(&client);
        }
        Ok(())
    }

    /// Serves a connection that has arrived at another session.
    pub fn take(self: &Arc<Self>, vm: u16, client: TcpStream) -> Result<(), Refusal> {
        let name = &self.name;
        let Some(port) = self.find(vm) else {
            return Err(Refusal::Missing(format!(
                "port {vm} of the session '{name}' is not available on this computer"
            )));
        };
        if port.exclusive {
            return Err(Refusal::Missing(format!(
                "port {vm} of the session '{name}' is exclusive, so it has no name"
            )));
        }
        // If the port got its number later than ours, we do not have its sockets yet.
        self.join(&port);
        let place = self.places.take();
        let place = place.ok_or_else(|| Refusal::Full(full(name)))?;
        let started = self.start(&port.connections, vm, client, place);
        started.map_err(|error| Refusal::Unavailable(error.to_string()))
    }

    /// Serves a connection that nobody has to look at, in a thread of its own.
    pub fn start(
        self: &Arc<Self>,
        connections: &Arc<Connections>,
        vm: u16,
        client: TcpStream,
        place: Place,
    ) -> io::Result<()> {
        let (inner, connections) = (Arc::clone(self), Arc::clone(connections));
        let handle = move || {
            if let Ok(Some(connection)) = prepare(Arc::new(client), &connections) {
                let _ = inner.pass_on(&connection, None, vm, &place);
            }
        };
        Builder::new().stack_size(STACK).spawn(handle).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        Others, Port, Ports, Refusal, Shared, Tunnels, Wanted,
        address::tests::free,
        tests::{FEW_CONNECTIONS, FEW_FILES, PATIENCE, shared, vm},
    };
    use std::{
        collections::BTreeMap,
        io::{self, Read, Write},
        net::{Shutdown, TcpListener, TcpStream},
        os::{fd::BorrowedFd, unix::net::UnixStream},
        sync::{Arc, Mutex, Weak},
        thread::{sleep, spawn},
        time::{Duration, Instant},
    };

    /// All sessions of a test. In reality, each is a process of its own.
    #[derive(Clone, Default)]
    struct Sessions(Arc<Mutex<BTreeMap<String, Weak<Ports>>>>);

    impl Sessions {
        fn all(&self) -> Vec<(String, Arc<Ports>)> {
            let all = self.0.lock().unwrap();
            let all = all.iter();
            all.filter_map(|(name, ports)| Some((name.clone(), ports.upgrade()?)))
                .collect()
        }

        /// The server on each port waits for a request, and then answers with the name and the port. After that, it sends
        /// everything back.
        fn start(&self, name: &str) -> Arc<Ports> {
            self.start_with(name, crate::FILES)
        }

        fn start_with(&self, name: &str, files: usize) -> Arc<Ports> {
            let text = name.to_owned();
            let (tunnels, connect) = vm(files, move |port, mut client: TcpStream| {
                let mut buffer = [0; 1000];
                let mut is_first = true;
                while let Ok(length @ 1..) = client.read(&mut buffer) {
                    if std::mem::take(&mut is_first) {
                        let _ = write!(client, "{text}:{port};");
                    }
                    let _ = client.write_all(&buffer[..length]);
                }
            });
            let others = Other(name.to_owned(), self.clone());
            let ports = Ports::new(name.to_owned(), tunnels, connect, others);
            let ports = Arc::new(ports);
            let mut all = self.0.lock().unwrap();
            all.insert(name.to_owned(), Arc::downgrade(&ports));
            ports
        }
    }

    /// One of them, whose name is also its ID
    struct Other(String, Sessions);

    impl Other {
        fn find(&self, name: &str) -> Result<Arc<Ports>, Refusal> {
            let mut all = self.1.all().into_iter();
            let found = all.find(|(other, _)| other == name);
            let found = found.map(|(_, ports)| ports);
            found.ok_or_else(|| Refusal::Missing("there is no such session".to_owned()))
        }
    }

    impl Others for Other {
        fn id(&self) -> &str {
            &self.0
        }

        fn hand_over(&self, name: &str, port: u16, client: BorrowedFd) -> Result<(), Refusal> {
            let client = client.try_clone_to_owned().unwrap().into();
            self.find(name)?.take(port, client)
        }

        fn give_back(&self, id: &str, port: u16, client: BorrowedFd) -> Result<(), Refusal> {
            let client = client.try_clone_to_owned().unwrap().into();
            self.find(id)?.take_back(port, client)
        }

        fn share(&self, port: u16) -> Option<Shared> {
            let others = self.1.all().into_iter().filter(|(name, _)| *name != self.0);
            let found = others
                .into_iter()
                .find_map(|(_, ports)| ports.share(port))?;
            let (files, listeners) = found.send().unwrap();
            Shared::receive(found.owner_id.clone(), files, listeners)
        }

        fn addresses(&self) -> Vec<String> {
            let names = self.1.all().into_iter();
            names.map(|(name, _)| format!("http://{name}/")).collect()
        }
    }

    fn connect(port: u16) -> TcpStream {
        let client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        client.set_read_timeout(Some(PATIENCE)).unwrap();
        client
    }

    /// The whole answer to a request for this host
    fn ask(port: u16, host: &str) -> io::Result<String> {
        let mut client = connect(port);
        write!(client, "GET / HTTP/1.1\r\nHost: {host}\r\n\r\n")?;
        client.shutdown(Shutdown::Write)?;
        let mut answer = String::new();
        client.read_to_string(&mut answer)?;
        Ok(answer)
    }

    fn assert_leads(port: u16, host: &str, to: &str) {
        let answer = ask(port, host).unwrap();
        let expected = format!("{to};GET / HTTP/1.1\r\nHost: {host}\r\n\r\n");
        assert_eq!(answer, expected, "{host}");
    }

    fn assert_page(port: u16, host: &str, status: &str) -> String {
        let answer = ask(port, host).unwrap();
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {status} ")),
            "{answer}"
        );
        answer
    }

    fn wait_for_name(port: &Port) {
        let start = Instant::now();
        while port.named() != Some(port.vm) {
            assert!(start.elapsed() < PATIENCE);
            sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn each_name_leads_to_its_session() {
        let sessions = Sessions::default();
        let (a, b) = (sessions.start("a"), sessions.start("b"));
        let number = free();
        let first = a.open(shared(number), None).unwrap();
        let second = b.open(shared(number), None).unwrap();
        assert_eq!((first.host, first.named()), (number, Some(number)));
        assert!(second.host > number);
        wait_for_name(&second);

        let (to_a, to_b) = (format!("a:{number}"), format!("b:{number}"));
        assert_leads(number, "a.hotdesk.localhost", &to_a);
        assert_leads(number, "b.hotdesk.localhost", &to_b);
        for host in ["localhost", "example.org"] {
            assert_leads(number, host, &to_a);
            assert_leads(second.host, host, &to_b);
        }
        // Its own number on the host works as well.
        assert_leads(second.host, "b.hotdesk.localhost", &to_b);
        // This session has no such port, although the other one does.
        let page = assert_page(second.host, "a.hotdesk.localhost", "404");
        assert!(page.contains("is not available"), "{page}");

        let page = assert_page(number, "c.hotdesk.localhost", "404");
        assert!(page.contains("no such session"), "{page}");
        assert!(page.contains("http://b/"), "{page}");
        let page = assert_page(number, "hotdesk.localhost", "200");
        assert!(page.contains("http://b/"), "{page}");
        let page = assert_page(number, "x.b.hotdesk.localhost", "400");
        assert!(!page.contains("http://b/"), "{page}");
    }

    #[test]
    fn names_go_on_without_the_first_session() {
        let sessions = Sessions::default();
        let (a, b, c) = (
            sessions.start("a"),
            sessions.start("b"),
            sessions.start("c"),
        );
        let number = free();
        let first = a.open(shared(number), None).unwrap();
        let others = [&b, &c].map(|ports| ports.open(shared(number), None).unwrap());
        for port in &others {
            wait_for_name(port);
        }
        // Connections do not need the first session once they have arrived.
        let mut client = connect(number);
        write!(
            client,
            "GET / HTTP/1.1\r\nHost: b.hotdesk.localhost\r\n\r\n"
        )
        .unwrap();
        client.read_exact(&mut [0; 5]).unwrap();
        a.end();
        drop((first, a));
        for _ in 0..20 {
            assert_leads(number, "b.hotdesk.localhost", &format!("b:{number}"));
            assert_leads(number, "c.hotdesk.localhost", &format!("c:{number}"));
        }
        client.write_all(b"still").unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let mut rest = String::new();
        client.read_to_string(&mut rest).unwrap();
        assert!(rest.ends_with("\r\n\r\nstill"), "{rest}");

        // Nothing leads to another session without saying so.
        let page = assert_page(number, "localhost", "404");
        assert!(page.contains("no session has this port"), "{page}");
        let page = assert_page(number, "example.org", "421");
        assert!(!page.contains("http://b/"), "{page}");
        let mut client = connect(number);
        client.write_all(b"\0\0").unwrap();
        assert!(client.read(&mut [0]).is_err());

        // Nobody else can have the port, and a new session gets a name there.
        assert!(TcpListener::bind(("127.0.0.1", number)).is_err());
        let a = sessions.start("a");
        let port = a.open(shared(number), None).unwrap();
        assert!(port.host > number);
        wait_for_name(&port);
        drop(others);
        assert_leads(number, "a.hotdesk.localhost", &format!("a:{number}"));
        drop(port);
        let start = Instant::now();
        while TcpListener::bind(("127.0.0.1", number)).is_err() {
            assert!(start.elapsed() < PATIENCE);
            sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_silent_client_can_still_ask_for_another_session_when_the_vm_is_gone() {
        let sessions = Sessions::default();
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("s");
        let tunnels = Tunnels::listen(&socket, crate::FILES).unwrap();
        // The VM ends soon after it has opened a tunnel.
        let open = move || {
            let (host, mut vm) = UnixStream::pair()?;
            let socket = socket.clone();
            spawn(move || -> io::Result<()> {
                let mut question = [0; 18];
                vm.read_exact(&mut question)?;
                let mut tunnel = UnixStream::connect(socket)?;
                tunnel.write_all(&question[2..])?;
                vm.write_all(&[1])?;
                // Until the client counts as silent, and the tunnel is in use
                sleep(super::GRACE * 3);
                Ok(())
            });
            Ok(host)
        };
        let others = Other("a".to_owned(), sessions.clone());
        let a = Ports::new("a".to_owned(), tunnels, open, others);
        let b = sessions.start("b");
        let port = a.open(shared(free()), None).unwrap();
        let _second = b.open(shared(port.host), Some(free())).unwrap();
        let mut client = connect(port.host);
        sleep(super::GRACE * 10);
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: b.hotdesk.localhost\r\n\r\n")
            .unwrap();
        let mut answer = [0; 2];
        client.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"b:");
    }

    #[test]
    fn a_name_works_at_once_after_the_first_connection() {
        let sessions = Sessions::default();
        let (a, b) = (sessions.start("a"), sessions.start("b"));
        let number = free();
        // The user has chosen another one, although this one is free.
        let port = b.open(shared(number), Some(free())).unwrap();
        sleep(super::DOUBT);
        let first = a.open(shared(number), None).unwrap();
        assert_eq!(first.host, number);
        let to_b = format!("b:{number}");
        assert_leads(number, "b.hotdesk.localhost", &to_b);
        wait_for_name(&port);
        drop(first);
        assert_leads(number, "b.hotdesk.localhost", &to_b);
    }

    #[test]
    fn the_name_means_the_port_in_the_vm() {
        let sessions = Sessions::default();
        let a = sessions.start("a");
        let (chosen, other) = (free(), free());
        let _first = a.open(shared(3000), Some(chosen)).unwrap();
        assert_leads(chosen, "a.hotdesk.localhost", "a:3000");
        // Now there also is one with this number.
        let _second = a.open(shared(chosen), Some(other)).unwrap();
        assert_leads(chosen, "a.hotdesk.localhost", &format!("a:{chosen}"));
        assert_leads(chosen, "localhost", "a:3000");
        // Also if the client waits first, so that there already is a way to the other port
        let mut client = connect(chosen);
        sleep(super::GRACE * 10);
        write!(
            client,
            "GET / HTTP/1.1\r\nHost: a.hotdesk.localhost\r\n\r\n"
        )
        .unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with(&format!("a:{chosen};")), "{answer}");
    }

    #[test]
    fn a_client_can_wait_before_it_says_a_name() {
        let sessions = Sessions::default();
        let (a, b) = (sessions.start("a"), sessions.start("b"));
        // Nothing listens on this port of the VM.
        let _first = a.open(shared(81), Some(free())).unwrap();
        let first = a.open(shared(3000), Some(free())).unwrap();
        let _second = b.open(shared(first.host), Some(free())).unwrap();
        let mut client = connect(first.host);
        sleep(super::GRACE * 10);
        let request = b"GET / HTTP/1.1\r\nHost: b.hotdesk.localhost\r\n\r\n";
        client.write_all(request).unwrap();
        let mut answer = [0; 2];
        client.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"b:");
    }

    #[test]
    fn a_port_can_be_closed_during_the_first_request() {
        let sessions = Sessions::default();
        let a = sessions.start("a");
        for text in ["", "GET / HT", "GET / HTTP/1.1\r\nHost: b.hot"] {
            for vm in [3000, 81] {
                let port = a.open(shared(vm), Some(free())).unwrap();
                let mut client = connect(port.host);
                client.write_all(text.as_bytes()).unwrap();
                sleep(super::GRACE * 5);
                let start = Instant::now();
                drop(port);
                let error = client.read(&mut [0]).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::ConnectionReset, "{text}");
                let limit = crate::MAX_HANDING_OVER + super::DOUBT / 2;
                assert!(start.elapsed() < limit, "{text}");
            }
        }
    }

    #[test]
    fn a_full_session_says_so() {
        let sessions = Sessions::default();
        let (a, b) = (sessions.start("a"), sessions.start_with("b", FEW_FILES));
        let number = free();
        let _first = a.open(shared(number), None).unwrap();
        let port = b.open(shared(number), None).unwrap();
        let clients: Vec<_> = (0..FEW_CONNECTIONS)
            .map(|_| {
                let mut client = connect(port.host);
                client.write_all(b"\0").unwrap();
                client.read_exact(&mut [0]).unwrap();
                client
            })
            .collect();
        let page = assert_page(number, "b.hotdesk.localhost", "503");
        assert!(page.contains("too many connections"), "{page}");
        assert_page(port.host, "b.hotdesk.localhost", "503");
        // A short time is no problem.
        let request = spawn(move || ask(number, "b.hotdesk.localhost").unwrap());
        sleep(super::MAX_FULL / 3);
        drop(clients);
        assert!(request.join().unwrap().starts_with("b:"));
    }

    #[test]
    fn a_port_leads_to_one_port_of_the_vm() {
        let sessions = Sessions::default();
        let (a, b) = (sessions.start("a"), sessions.start("b"));
        let number = free();
        let first = a.open(shared(number), None).unwrap();
        let second = b.open(shared(number), None).unwrap();
        wait_for_name(&second);
        drop(first);
        // Both could get the same sockets back.
        for _ in 0..20 {
            let open = [3000, 4000].map(|vm| {
                let a = Arc::clone(&a);
                spawn(move || a.open(shared(vm), Some(number)).ok())
            });
            let open = open.map(|thread| thread.join().unwrap());
            assert_eq!(open.iter().flatten().count(), 1);
        }
    }

    #[test]
    fn connections_that_say_nothing_do_not_block_names() {
        let sessions = Sessions::default();
        let (a, b) = (sessions.start("a"), sessions.start("b"));
        let number = free();
        let first = a.open(shared(number), None).unwrap();
        let second = b.open(shared(number), None).unwrap();
        wait_for_name(&second);
        let to_b = format!("b:{number}");
        // Also those that never finish a request. After the end of the first session, they arrive at the second.
        for text in ["", "GET / HTTP/1.1\r\nHost: b", "end"] {
            if text == "end" {
                a.end();
            }
            let _silent: Vec<_> = (0..crate::MAX_CONNECTIONS + crate::MAX_WAITING)
                .map(|count| {
                    // The system only keeps 128 that nobody has accepted yet.
                    if count % 100 == 0 {
                        sleep(super::GRACE * 15);
                    }
                    let mut client = connect(number);
                    client.write_all(text.as_bytes()).unwrap();
                    client
                })
                .collect();
            for _ in 0..5 {
                let start = Instant::now();
                assert_leads(number, "b.hotdesk.localhost", &to_b);
                assert!(start.elapsed() < super::DOUBT, "{text}");
            }
        }
        drop(first);
    }

    #[test]
    fn many_requests_at_once_all_arrive() {
        let sessions = Sessions::default();
        let (a, b) = (sessions.start("a"), sessions.start("b"));
        let number = free();
        let _first = a.open(shared(number), None).unwrap();
        let _second = b.open(shared(number), None).unwrap();
        // The system only keeps 128 that nobody has accepted yet.
        let clients = [(); 100].map(|()| {
            spawn(move || {
                for _ in 0..3 {
                    let answer = ask(number, "b.hotdesk.localhost").unwrap();
                    assert!(answer.starts_with("b:"), "{answer}");
                }
            })
        });
        for client in clients {
            client.join().unwrap();
        }
    }

    #[test]
    fn a_session_gets_its_port_back() {
        let sessions = Sessions::default();
        let (a, b, c) = (
            sessions.start("a"),
            sessions.start("b"),
            sessions.start("c"),
        );
        let number = free();
        let first = a.open(shared(number), None).unwrap();
        let second = b.open(shared(number), None).unwrap();
        wait_for_name(&second);
        drop(first);
        assert_page(number, "localhost", "404");
        // Another one does not get it.
        let third = c.open(shared(number), None).unwrap();
        assert!(third.host > number);
        wait_for_name(&third);
        for host in [None, Some(number)] {
            let first = a.open(shared(number), host).unwrap();
            assert_eq!(first.host, number);
            // It does not matter which session accepts the connection.
            for _ in 0..20 {
                for (host, to) in [
                    ("localhost", "a"),
                    ("example.org", "a"),
                    ("a.hotdesk.localhost", "a"),
                    ("b.hotdesk.localhost", "b"),
                    ("c.hotdesk.localhost", "c"),
                ] {
                    assert_leads(number, host, &format!("{to}:{number}"));
                }
            }
            // Also if the client says nothing at first
            let mut client = connect(number);
            sleep(super::GRACE * 10);
            client.write_all(b"\0").unwrap();
            client.read_exact(&mut [0; 2]).unwrap();
            drop(first);
            // The end reaches also those that another session has accepted.
            assert_eq!(
                io::copy(&mut client, &mut io::sink()).unwrap_err().kind(),
                io::ErrorKind::ConnectionReset
            );
            assert_page(number, "localhost", "404");
        }
        assert!(TcpListener::bind(("127.0.0.1", number)).is_err());
    }

    #[test]
    fn an_exclusive_port_belongs_to_one_session() {
        let sessions = Sessions::default();
        let (a, b) = (sessions.start("a"), sessions.start("b"));
        let number = free();
        let exclusive = Wanted {
            vm: number,
            exclusive: true,
        };
        let first = a.open(exclusive, None).unwrap();
        assert_eq!((first.host, first.named()), (number, None));
        // The other one only gets its own number.
        let second = b.open(shared(number), None).unwrap();
        assert!(second.host > number);
        assert_eq!(second.settled_name(PATIENCE), Some(second.host));
        let to_a = format!("a:{number}");
        for host in [
            "foobar.localhost",
            "api.localhost",
            "localhost",
            "a.hotdesk.localhost",
            "b.hotdesk.localhost",
            "hotdesk.localhost",
            "x.b.hotdesk.localhost",
        ] {
            assert_leads(number, host, &to_a);
        }
        let to_b = format!("b:{number}");
        assert_leads(second.host, "b.hotdesk.localhost", &to_b);
        let page = assert_page(second.host, "a.hotdesk.localhost", "404");
        assert!(page.contains("not available"), "{page}");
        // It is the same port, so it stays exclusive. The other way round is not possible.
        assert!(a.open(shared(number), None).unwrap().exclusive);
        let error = b.open(exclusive, None).err().unwrap().to_string();
        assert!(error.contains("not exclusively"), "{error}");

        // Nobody takes it over.
        drop(first);
        let third = b.open(shared(number), Some(number)).unwrap();
        assert_leads(number, "foobar.localhost", &to_b);
        // Now others have names there, so nobody can have it alone.
        let first = a.open(shared(number), None).unwrap();
        wait_for_name(&first);
        for host in ["foobar.localhost", "api.localhost", "my-hotdesk.localhost"] {
            assert_leads(number, host, &to_b);
        }
        drop(third);
        let c = sessions.start("c");
        let fourth = c.open(exclusive, None).unwrap();
        assert!(fourth.host > number);
        // Its name leads nowhere, also where others have theirs.
        let page = assert_page(number, "c.hotdesk.localhost", "404");
        assert!(page.contains("is exclusive"), "{page}");
    }
}
