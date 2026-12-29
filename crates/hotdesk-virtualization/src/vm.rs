//! A VM that runs, and its connections.

use std::{
    os::{
        fd::{BorrowedFd, OwnedFd},
        unix::net::UnixStream,
    },
    sync::mpsc::{Receiver, Sender, channel},
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use block2::RcBlock;
use hotdesk_vm::Machine;
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_foundation::NSError;
use objc2_virtualization::{
    VZVirtioSocketConnection, VZVirtioSocketDevice, VZVirtioSocketListener,
    VZVirtioSocketListenerDelegate, VZVirtualMachine, VZVirtualMachineDelegate,
};

use crate::{
    configuration, explain,
    queue::{OnQueue, end_on_unwind},
};

/// How long the framework may take for a new connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Receives a connection that the VM has opened. Everything else waits until it returns.
pub type Handler = Box<dyn Fn(UnixStream) + Send>;

type Answer<T> = Result<T, String>;

/// A VM of this process. It ends with the process.
#[derive(Clone, Copy)]
pub struct Vm(&'static OnQueue<Objects>);

struct Objects {
    vm: Retained<VZVirtualMachine>,
    socket: Retained<VZVirtioSocketDevice>,
    // The VM does not keep them alive.
    _watcher: Retained<Watcher>,
    _doors: Vec<(Retained<VZVirtioSocketListener>, Retained<Door>)>,
}

impl Vm {
    /// Returns once the VM runs, however long that takes. `console` receives what its system writes, and `doors` the connections that it opens to
    /// these ports. The result tells once why the VM has ended by itself: an error is one of the framework, not one of the
    /// system in the VM.
    ///
    /// The channels and the port for the clock are up to the caller.
    pub fn start(
        machine: &Machine,
        console: OwnedFd,
        doors: Vec<(u32, Handler)>,
    ) -> Result<(Self, Receiver<Answer<()>>)> {
        let (ended, end) = channel();
        let vm = Self(OnQueue::create(|queue| -> Result<Objects> {
            let configuration =
                configuration::create(machine, console).context("cannot set up the VM")?;
            let watcher = Watcher::alloc().set_ivars(ended);
            // SAFETY: `init` of NSObject has this type.
            let watcher: Retained<Watcher> = unsafe { msg_send![super(watcher), init] };
            // SAFETY: On the queue that the VM gets, which is serial. The configuration was validated. The delegate has
            // the right type, and is kept in `Objects` as long as the VM.
            let (vm, socket) = unsafe {
                let vm = VZVirtualMachine::initWithConfiguration_queue(
                    VZVirtualMachine::alloc(),
                    &configuration,
                    queue,
                );
                vm.setDelegate(Some(ProtocolObject::from_ref(&*watcher)));
                let socket = vm.socketDevices().firstObject();
                (vm, socket)
            };
            let socket = socket.and_then(|device| device.downcast().ok());
            let socket: Retained<VZVirtioSocketDevice> =
                socket.context("the VM has no device for connections")?;
            let doors = doors.into_iter();
            let doors = doors.map(|(port, handler)| listen(&socket, port, handler));
            Ok(Objects {
                _doors: doors.collect(),
                _watcher: watcher,
                vm,
                socket,
            })
        })?);

        let (sender, started) = channel();
        vm.0.run(move |objects| {
            // SAFETY: On the queue. The block has the type that the framework expects, and it keeps a copy of it.
            unsafe { objects.vm.startWithCompletionHandler(&answer(sender)) };
        });
        let started = started.recv().context("the framework gives no answer")?;
        started.map_err(|reason| anyhow!("cannot start the VM: {reason}"))?;
        Ok((vm, end))
    }

    /// Opens a connection to a port of the VM. Fails if nobody listens there.
    pub fn connect(self, port: u32) -> Result<UnixStream> {
        let (sender, connected) = channel();
        self.0.run(move |objects| {
            let answer = RcBlock::new(
                move |connection: *mut VZVirtioSocketConnection, error: *mut NSError| {
                    end_on_unwind(|| {
                        // SAFETY: The framework passes null or an object that is valid until this returns.
                        let answer = match unsafe { (connection.as_ref(), error.as_ref()) } {
                            (Some(connection), _) => stream(connection),
                            (None, Some(error)) => Err(explain(error)),
                            (None, None) => Err("no reason given".to_owned()),
                        };
                        let _ = sender.send(answer);
                    });
                },
            );
            let socket = &objects.socket;
            // SAFETY: As for the start
            unsafe { socket.connectToPort_completionHandler(port, &answer) };
        });
        let connected = connected.recv_timeout(CONNECT_TIMEOUT);
        let connected = connected.context("the framework gives no answer")?;
        connected.map_err(|reason| anyhow!("cannot connect to port {port} of the VM: {reason}"))
    }
}

/// Passes on whether something has worked.
fn answer(sender: Sender<Answer<()>>) -> RcBlock<dyn Fn(*mut NSError)> {
    RcBlock::new(move |error: *mut NSError| {
        end_on_unwind(|| {
            // SAFETY: The framework passes null or an error that is valid until this returns.
            let error = unsafe { error.as_ref() };
            let _ = sender.send(error.map_or(Ok(()), |error| Err(explain(error))));
        });
    })
}

/// A descriptor of our own. The framework closes the original together with its object.
fn stream(connection: &VZVirtioSocketConnection) -> Answer<UnixStream> {
    // SAFETY: On the queue, where the framework calls back
    let number = unsafe { connection.fileDescriptor() };
    if number < 0 {
        return Err("the connection is already closed".to_owned());
    }
    // SAFETY: It is open as long as `connection` lives, which is longer than this function runs, and nobody closes it in
    // the meantime, because that would also have to happen on the queue.
    let original = unsafe { BorrowedFd::borrow_raw(number) };
    let own = original.try_clone_to_owned().map(UnixStream::from);
    own.and_then(|stream| stream.set_nonblocking(false).map(|()| stream))
        .map_err(|error| error.to_string())
}

fn listen(
    socket: &VZVirtioSocketDevice,
    port: u32,
    handler: Handler,
) -> (Retained<VZVirtioSocketListener>, Retained<Door>) {
    let door = Door::alloc().set_ivars(handler);
    // SAFETY: `init` of NSObject has this type.
    let door: Retained<Door> = unsafe { msg_send![super(door), init] };
    // SAFETY: On the queue. The delegate has the right type, and the caller keeps it as long as the VM.
    unsafe {
        let listener = VZVirtioSocketListener::new();
        listener.setDelegate(Some(ProtocolObject::from_ref(&*door)));
        socket.setSocketListener_forPort(&listener, port);
        (listener, door)
    }
}

define_class!(
    /// Hears when the VM ends by itself.
    // SAFETY: NSObject has no rules for subclasses, and this has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Sender<Answer<()>>]
    struct Watcher;

    // SAFETY: The protocol has no rules.
    unsafe impl NSObjectProtocol for Watcher {}

    // SAFETY: The methods have the types that the protocol declares.
    unsafe impl VZVirtualMachineDelegate for Watcher {
        #[unsafe(method(guestDidStopVirtualMachine:))]
        fn stopped(&self, _: &VZVirtualMachine) {
            end_on_unwind(|| {
                let _ = self.ivars().send(Ok(()));
            });
        }

        #[unsafe(method(virtualMachine:didStopWithError:))]
        fn failed(&self, _: &VZVirtualMachine, error: &NSError) {
            end_on_unwind(|| {
                let _ = self.ivars().send(Err(explain(error)));
            });
        }
    }
);

define_class!(
    /// Accepts the connections of the VM to one port.
    // SAFETY: NSObject has no rules for subclasses, and this has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Handler]
    struct Door;

    // SAFETY: The protocol has no rules.
    unsafe impl NSObjectProtocol for Door {}

    // SAFETY: The method has the type that the protocol declares.
    unsafe impl VZVirtioSocketListenerDelegate for Door {
        #[unsafe(method(listener:shouldAcceptNewConnection:fromSocketDevice:))]
        fn accept(
            &self,
            _: &VZVirtioSocketListener,
            connection: &VZVirtioSocketConnection,
            _: &VZVirtioSocketDevice,
        ) -> bool {
            end_on_unwind(|| stream(connection).map(self.ivars()).is_ok())
        }
    }
);
