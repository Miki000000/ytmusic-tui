//@ rules: select-timer-reset
//@ file: src/pump.rs
use tokio::io::AsyncReadExt;
use tokio::time;
use tokio::time::{interval, sleep, sleep_until, timeout, Duration};

async fn timers(mut rx: Receiver, mut reader: Reader, mut lines: Lines, deadline: Instant) {
    loop {
        tokio::select! {
            _ = sleep(Duration::from_secs(5)) => {} //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
        tokio::select! {
            _ = tokio::time::sleep(DELAY) => {} //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
        tokio::select! {
            _ = time::sleep(DELAY) => {} //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
        tokio::select! {
            _ = sleep_until(deadline) => {} //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
        tokio::select! {
            done = timeout(DELAY, rx.recv()) => handle(done), //~ select-timer-reset
            Some(line) = lines.next_line() => handle(line),
        }
        tokio::select! {
            _ = sleep(DELAY), if armed => {} //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
    }
}

async fn timer_in_other_loops(mut rx: Receiver) {
    while running() {
        tokio::select! {
            _ = sleep(DELAY) => {} //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
    }
    for _ in 0..RETRIES {
        tokio::select! {
            _ = sleep(DELAY) => {} //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
    }
}

async fn not_cancel_safe(mut reader: Reader, mut writer: Writer, mut rx: Receiver) {
    loop {
        tokio::select! {
            read = reader.read_exact(&mut buf) => handle(read), //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
        tokio::select! {
            read = reader.read_to_end(&mut out) => handle(read), //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
        tokio::select! {
            read = reader.read_to_string(&mut text) => handle(read), //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
        tokio::select! {
            read = reader.read_line(&mut text) => handle(read), //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
        tokio::select! {
            read = reader.read_until(b'\n', &mut out) => handle(read), //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
        tokio::select! {
            sent = writer.write_all(&data) => handle(sent), //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
        tokio::select! {
            sent = writer.write_all_buf(&mut data) => handle(sent), //~ select-timer-reset
            Some(msg) = rx.recv() => handle(msg),
        }
    }
}

async fn fine(mut rx: Receiver, mut reader: Reader, mut lines: Lines, mut tick: Interval) {
    let timer = sleep(DELAY);
    tokio::pin!(timer);
    let pending = reader.read_exact(&mut buf);
    tokio::pin!(pending);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            Some(msg) = rx.recv() => handle(msg),
            Some(line) = lines.next_line() => handle(line),
            Some(item) = stream.next() => handle(item),
            n = reader.read(&mut buf) => handle(n),
            _ = &mut timer => {}
            done = &mut pending => handle(done),
        }
    }
}

async fn handler_may_sleep(mut rx: Receiver) {
    loop {
        tokio::select! {
            Some(msg) = rx.recv() => {
                sleep(DELAY).await;
                handle(msg);
            }
            _ = rx.closed() => break,
        }
    }
}

async fn outside_loop(mut rx: Receiver) {
    tokio::select! {
        _ = sleep(DELAY) => {}
        Some(msg) = rx.recv() => handle(msg),
    }
}

async fn task_per_iteration(mut rx: Receiver) {
    loop {
        tokio::spawn(async move {
            tokio::select! {
                _ = sleep(DELAY) => {}
                Some(msg) = rx.recv() => handle(msg),
            }
        });
    }
}

async fn other_sleep(mut rx: Receiver) {
    loop {
        let wait = interval(DELAY);
        tokio::select! {
            _ = std::thread::sleep(DELAY) => {}
            Some(msg) = rx.recv() => handle(msg),
        }
    }
}

//@ file: src/clean.rs
async fn quiet(mut rx: Receiver, mut tick: Interval) {
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            Some(msg) = rx.recv() => handle(msg),
        }
    }
}
