//! Wisp: what a sandboxed page can still do, and that messages get through unharmed.
//! It has its own `main`, because it starts itself as the page.
#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let [_, mode, token] = &args[..] {
        if mode == "--content-process" {
            return page::run(token);
        }
    }
    keeper();
}

#[cfg(windows)]
use ipc_channel::{
    ipc::{self, IpcOneShotServer, IpcReceiver, IpcSender, IpcSharedMemory},
    sandbox,
};
#[cfg(windows)]
use serde::{Deserialize, Serialize};

#[cfg(windows)]
#[derive(Serialize, Deserialize)]
struct Work {
    file: std::path::PathBuf,
    port: u16,
    /// Makes the first message larger than a pipe, in a channel that the page made.
    ballast: Vec<u8>,
    /// Channels in both directions, and one inside another.
    orders: IpcReceiver<Order>,
    results: IpcSender<Answer>,
}
#[cfg(windows)]
#[derive(Serialize, Deserialize)]
enum Order {
    Nested(IpcReceiver<IpcReceiver<String>>),
    Memory(IpcSharedMemory),
    Big(Vec<u8>, IpcSender<usize>),
    Done,
}
#[cfg(windows)]
#[derive(Serialize, Deserialize, Debug)]
enum Answer {
    Escapes(Vec<String>),
    Text(String),
    Sum(u64),
    Reply(IpcSender<String>),
    Big(Vec<u8>),
    Forged(bool),
}

#[cfg(windows)]
impl PartialEq for Answer {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Escapes(a), Self::Escapes(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Sum(a), Self::Sum(b)) => a == b,
            (Self::Big(a), Self::Big(b)) => a == b,
            (Self::Forged(a), Self::Forged(b)) => a == b,
            _ => false,
        }
    }
}

#[cfg(windows)]
fn keeper() {
    use std::sync::{Arc, Mutex};
    let program = std::env::current_exe().unwrap();
    sandbox::allow(&program).unwrap();
    sandbox::keep(program.clone());
    let heard = Arc::new(Mutex::new(vec![]));
    let list = heard.clone();
    sandbox::listen(move |tag, data| list.lock().unwrap().push((tag, data.to_vec())));
    sandbox::greet(|| vec![(20, b"hello".to_vec())]);

    let file = program.with_extension("secret");
    std::fs::write(&file, "private").unwrap();
    let web = std::net::TcpListener::bind("127.0.0.1:0").unwrap();

    let (server, token) = IpcOneShotServer::<IpcSender<Work>>::new().unwrap();
    let mut child = sandbox::spawn(&token).unwrap();
    let (_, start) = server
        .accept()
        .unwrap_or_else(|e| {
            std::thread::sleep(std::time::Duration::from_secs(1));
            panic!("{e}, the page ended with {:x?}", child.status())
        });
    let (order, orders) = ipc::channel().unwrap();
    let (results, answer) = ipc::channel().unwrap();

    // These wait in the channel before the page gets it.
    let (inner, inner_end) = ipc::channel().unwrap();
    let (outer, outer_end) = ipc::channel().unwrap();
    inner.send("nested".to_owned()).unwrap();
    outer.send(inner_end).unwrap();
    order.send(Order::Nested(outer_end)).unwrap();
    start
        .send(Work {
            file: file.clone(),
            port: web.local_addr().unwrap().port(),
            ballast: vec![4; 1_000_000],
            orders,
            results,
        })
        .unwrap();

    match answer.recv().unwrap() {
        Answer::Escapes(list) => assert!(list.is_empty(), "the page could: {list:?}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(answer.recv().unwrap(), Answer::Text("nested".into()));
    order
        .send(Order::Memory(IpcSharedMemory::from_bytes(&[3; 100_000])))
        .unwrap();
    assert_eq!(answer.recv().unwrap(), Answer::Sum(300_000));
    // Larger than a pipe, in both directions.
    let (size, sizes) = ipc::channel().unwrap();
    order.send(Order::Big(vec![7; 3_000_000], size)).unwrap();
    assert_eq!(sizes.recv().unwrap(), 3_000_000);
    assert_eq!(answer.recv().unwrap(), Answer::Big(vec![9; 2_000_000]));
    // Nobody reads this. The sender must not wait for that.
    let (unread, dropped) = ipc::channel().unwrap();
    unread.send(vec![5u8; 3_000_000]).unwrap();
    drop(dropped);
    // The page made this channel.
    match answer.recv().unwrap() {
        Answer::Reply(sender) => sender.send("back".to_owned()).unwrap(),
        other => panic!("{other:?}"),
    }
    assert_eq!(answer.recv().unwrap(), Answer::Text("back".into()));
    assert_eq!(answer.recv().unwrap(), Answer::Forged(false));

    // Many messages with handles from two sides at once.
    let begin = std::time::Instant::now();
    for _ in 0..2000 {
        order
            .send(Order::Memory(IpcSharedMemory::from_bytes(&[1; 64])))
            .unwrap();
    }
    for _ in 0..2000 {
        assert_eq!(answer.recv().unwrap(), Answer::Sum(64));
    }
    println!("2000 messages with memory: {:?}", begin.elapsed());
    // When a page ends, what waits for nobody is released, and nothing else.
    let (kept, later) = ipc::channel().unwrap();
    kept.send(vec![6u8; 3_000_000]).unwrap();
    order.send(Order::Done).unwrap();
    child.wait();
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(sandbox::waiting(), 1);
    assert_eq!(later.recv().unwrap(), vec![6u8; 3_000_000]);
    assert_eq!(sandbox::waiting(), 0);
    let heard = heard.lock().unwrap();
    assert_eq!(*heard, [(21, b"hello".to_vec())]);
    std::fs::remove_file(file).unwrap();
    println!("sandbox ok");
}

#[cfg(windows)]
mod page {
    use super::*;
    use std::time::Duration;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_DUP_HANDLE, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub fn run(token: &str) {
        let keeper: u32 = token.rsplit(':').next().unwrap().parse().unwrap();
        sandbox::listen(|tag, data| {
            assert_eq!(tag, 20);
            let data = data.to_vec();
            std::thread::spawn(move || sandbox::report(21, &data));
        });
        let token = sandbox::enter(token).unwrap();
        let (start, work) = ipc::channel::<Work>().unwrap();
        IpcSender::connect(token).unwrap().send(start).unwrap();
        let work = work.recv().unwrap();
        assert_eq!(work.ballast, vec![4; 1_000_000]);
        let send = |answer| work.results.send(answer).unwrap();

        let mut could = vec![];
        let mut check = |what: &str, escaped: bool| {
            if escaped {
                could.push(what.to_owned());
            }
        };
        check("read a file", std::fs::read(&work.file).is_ok());
        check("write a file", std::fs::write(&work.file, "x").is_ok());
        let home = std::env::var("USERPROFILE").unwrap();
        check("list the home folder", std::fs::read_dir(&home).is_ok());
        let address = ([127, 0, 0, 1], work.port).into();
        let wait = Duration::from_secs(1);
        check(
            "connect to this computer",
            std::net::TcpStream::connect_timeout(&address, wait).is_ok(),
        );
        check(
            "connect to the internet",
            std::net::TcpStream::connect_timeout(&([1, 1, 1, 1], 443).into(), wait).is_ok(),
        );
        for rights in [PROCESS_DUP_HANDLE, PROCESS_QUERY_LIMITED_INFORMATION] {
            let opened = unsafe { OpenProcess(rights, false, keeper) };
            check("open the browser", opened.is_ok());
        }
        let shell = std::process::Command::new("cmd.exe").arg("/c exit").status();
        check("start a program", shell.is_ok());
        send(Answer::Escapes(could));

        while let Ok(order) = work.orders.recv() {
            match order {
                Order::Nested(outer) => {
                    let inner = outer.recv().unwrap();
                    send(Answer::Text(inner.recv().unwrap()));
                },
                Order::Memory(memory) => {
                    send(Answer::Sum(memory.iter().map(|b| u64::from(*b)).sum()));
                },
                Order::Big(data, size) => {
                    assert!(data.iter().all(|b| *b == 7));
                    size.send(data.len()).unwrap();
                    send(Answer::Big(vec![9; 2_000_000]));
                    let (sender, receiver) = ipc::channel().unwrap();
                    send(Answer::Reply(sender));
                    send(Answer::Text(receiver.recv().unwrap()));
                    // Ask for handles of the browser that nobody sent.
                    send(Answer::Forged(sandbox::forge()));
                },
                Order::Done => break,
            }
        }
    }
}
