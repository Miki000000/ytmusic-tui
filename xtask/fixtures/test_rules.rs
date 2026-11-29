//@ rules: test-cannot-fail, tautological-assert, assert-in-detached-task, masked-test-failure, cfg-test-in-production, fixed-temp-path
//@ file: src/bad.rs
#[test]
fn early_return_in_let_else() {
    let index = parse(&file);
    let Some(index) = index else {
        return; //~ test-cannot-fail
    };
    assert_eq!(index.len, 1, "len");
}

#[test]
fn early_return_in_if() {
    if skip() {
        return; //~ test-cannot-fail
    }
    assert!(run(), "runs");
}

#[test]
fn early_ok_return() -> Result<(), Failure> {
    if skip() {
        return Ok(()); //~ test-cannot-fail
    }
    assert!(run(), "runs");
    Ok(())
}

#[test]
fn conditional_assert() {
    if let Some(found) = run() { //~ test-cannot-fail
        assert_eq!(found, 1, "found");
    }
}

#[test]
fn trivial_arm() {
    match run() {
        Ok(found) => assert_eq!(found, 1, "found"),
        Err(_) => {} //~ test-cannot-fail
    }
}

fn tautologies() {
    assert_eq!(width, width, "same"); //~ tautological-assert
    assert_ne!(state.count, state.count, "differ"); //~ tautological-assert
    assert_eq!(1, 1, "one"); //~ tautological-assert
    assert_eq!(2 + 2, 4, "sum"); //~ tautological-assert
    assert!(width == width, "same"); //~ tautological-assert
    assert!(a.b != a.b, "differ"); //~ tautological-assert
}

#[test]
fn detached() {
    std::thread::spawn(|| { //~ assert-in-detached-task
        assert!(run(), "runs");
    });
    let _handle = tokio::spawn(async { //~ assert-in-detached-task
        assert!(run().await, "runs");
    });
    let _ = std::thread::spawn(|| assert!(run(), "runs")); //~ assert-in-detached-task
}

fn background() {
    tokio::task::spawn_blocking(|| assert!(run(), "runs")); //~ assert-in-detached-task
}

#[test]
fn masked() {
    assert_eq!(parse(&text).unwrap_or_default(), 0, "count"); //~ masked-test-failure
    let size = read(&text).unwrap_or_default();
    assert_eq!(size, "", "size"); //~ masked-test-failure
    assert_eq!(parse(&text).unwrap_or(5), 5, "five"); //~ masked-test-failure
    assert_eq!(parse(&text).unwrap_or_else(|_| 5), 5, "five"); //~ masked-test-failure
    assert_eq!(parse(&text).map_or(5, |v| v), 5, "five"); //~ masked-test-failure
    assert_eq!(parse(&a).unwrap_or(1), parse(&b).unwrap_or(2), "same"); //~ masked-test-failure
    assert!(parse(&text).unwrap_or_default() == Vec::new(), "empty"); //~ masked-test-failure
}

fn production() {
    if cfg!(test) { //~ cfg-test-in-production
        shortcut();
    }
}

#[cfg(not(test))] //~ cfg-test-in-production
fn real_only() {}

#[test]
fn writes_to_tmp() {
    std::fs::write("/tmp/ytm-out", b"x").expect("writes"); //~ fixed-temp-path
    let file = std::fs::File::create("/tmp/ytm-file").expect("creates"); //~ fixed-temp-path
    let dir = std::env::temp_dir().join(format!("ytmusic-tui-test-{}", std::process::id())); //~ fixed-temp-path
    let base = std::env::temp_dir();
    let other = base.join("fixed"); //~ fixed-temp-path
}

//@ file: src/clean.rs
#[test]
fn returns_an_error() -> Result<(), Failure> {
    if bad() {
        return Err(Failure);
    }
    Ok(())
}

#[test]
fn asserts_before_returning() {
    assert!(run(), "runs");
    if done() {
        return;
    }
}

#[test]
fn loops_are_not_judged() {
    for item in items() {
        if item.ready {
            assert!(item.ok, "ok");
        }
        if item.skip {
            return;
        }
    }
    assert!(run(), "runs");
}

#[test]
fn closures_are_not_judged() {
    let f = |x: u8| {
        if x > 1 {
            return;
        }
    };
    f(1);
    assert!(run(), "runs");
}

#[test]
fn both_branches_assert() {
    if flag() {
        assert!(a(), "a");
    } else {
        assert!(b(), "b");
    }
}

#[test]
fn every_arm_fails_or_asserts() {
    match run() {
        Ok(v) => assert_eq!(v, 1, "v"),
        Err(_) => panic!("failed"),
    }
}

fn not_a_test() {
    if flag() {
        assert!(a(), "a");
    }
    return;
}

fn real_checks() {
    assert_eq!(hash(&x), hash(&x), "stable");
    assert_eq!(a.clone(), a, "clone");
    assert_eq!(width, 4, "width");
    assert_eq!(x.len(), 1, "len");
    assert!(width == limit, "fits");
    assert_eq!(a.b, a.c, "fields");
}

#[test]
fn joined() {
    let handle = std::thread::spawn(|| assert!(run(), "runs"));
    handle.join().expect("thread ends");
    let task = tokio::spawn(async { assert!(run().await, "runs") });
    task.await.expect("task ends");
    std::thread::spawn(|| assert!(run(), "runs")).join().expect("joins");
    tokio::task::spawn_blocking(|| assert!(run(), "runs")).await.expect("ends");
    handles.push(std::thread::spawn(|| assert!(run(), "runs")));
    std::thread::spawn(|| run());
}

#[test]
fn honest_fallbacks() {
    assert_eq!(parse(&text).unwrap_or_default(), 7, "seven");
    assert_eq!(parse(&text).unwrap_or(5), 6, "six");
    assert_eq!(parse(&text).expect("parses"), 0, "zero");
}

#[cfg_attr(test, derive(Debug))]
struct Shown;

#[cfg(any(test, feature = "x"))]
fn maybe() {}

#[cfg(test)]
use helper::Thing;

#[cfg(test)]
mod tests {
    fn gated() {
        if cfg!(test) {}
    }

    #[cfg(not(test))]
    fn unused() {}
}

#[test]
fn names_its_dir() {
    let dir = std::env::temp_dir().join(format!("{}-{}", "names_its_dir", std::process::id()));
    let again = std::env::temp_dir().join(module_path!());
    let scratch = tempfile::tempdir().expect("tempdir");
    std::fs::write(scratch.path().join("out"), b"x").expect("writes");
    let name = format!("names_its_dir-{}", std::process::id());
    let named = std::env::temp_dir().join(name);
}

fn not_a_test_either() {
    std::fs::write("/tmp/x", b"x");
}
