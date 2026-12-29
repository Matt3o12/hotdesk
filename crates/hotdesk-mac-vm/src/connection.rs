//! Passes on what the two ends of a connection send.

use std::{io, net::Shutdown, os::unix::net::UnixStream, thread::Builder, thread::scope};

use hotdesk_wake::Wakeable;

/// Enough to pass something on. There can be many of these threads.
pub const STACK: usize = 256 << 10;

/// Returns once both ends have finished sending, or one of them is gone.
pub fn pass_on(host: &UnixStream, vm: &UnixStream) {
    scope(|scope| {
        let to_vm = Builder::new().stack_size(STACK);
        if to_vm.spawn_scoped(scope, || copy(host, vm)).is_ok() {
            copy(vm, host);
        }
    });
}

/// When one side has finished sending, the other has to notice it, and can still send.
fn copy(from: &UnixStream, to: &UnixStream) {
    if io::copy(&mut Wakeable(from), &mut &*to).is_ok() {
        let _ = to.shutdown(Shutdown::Write);
    } else {
        // Ends the other direction as well, which could wait for something that never comes.
        let _ = from.shutdown(Shutdown::Both);
        let _ = to.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        thread::{JoinHandle, spawn},
    };

    fn start() -> (UnixStream, UnixStream, JoinHandle<()>) {
        let (client, host) = UnixStream::pair().unwrap();
        let (vm, server) = UnixStream::pair().unwrap();
        (client, server, spawn(move || pass_on(&host, &vm)))
    }

    #[test]
    fn one_side_can_finish_before_the_other() {
        // In both directions, because each of the two sides can be the client.
        for swap in [false, true] {
            let (client, server, passing) = start();
            let (mut client, mut server) = if swap {
                (server, client)
            } else {
                (client, server)
            };
            client.write_all(b"question").unwrap();
            client.shutdown(Shutdown::Write).unwrap();
            let mut text = String::new();
            server.read_to_string(&mut text).unwrap();
            assert_eq!(text, "question");
            server.write_all(b"answer").unwrap();
            drop(server);
            text.clear();
            client.read_to_string(&mut text).unwrap();
            assert_eq!(text, "answer");
            passing.join().unwrap();
        }
    }

    #[test]
    fn a_side_that_is_gone_ends_the_connection() {
        let (client, mut server, passing) = start();
        drop(client);
        // Whoever sends to it gets an error soon.
        while server.write_all(&[0; 1 << 10]).is_ok() {}
        passing.join().unwrap();
    }
}
