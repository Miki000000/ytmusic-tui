//@ rules: secret-in-debug
//@ file: src/session.rs
#[derive(Debug)]
struct Login {
    user: String,
    password: String, //~ secret-in-debug
}

#[derive(Clone, Debug, PartialEq)]
struct Session {
    sapisid: String, //~ secret-in-debug
    auth_token: String, //~ secret-in-debug
    cookies: Vec<Cookie>, //~ secret-in-debug
    api_key: String, //~ secret-in-debug
    apikey: String, //~ secret-in-debug
    private_key: Vec<u8>, //~ secret-in-debug
    client_secret: String, //~ secret-in-debug
    credential: Creds, //~ secret-in-debug
    passwd: String, //~ secret-in-debug
}

#[derive(std::fmt::Debug)]
struct Qualified {
    token: String, //~ secret-in-debug
}

#[derive(fmt::Debug)]
struct Short {
    token: String, //~ secret-in-debug
}

#[derive(Debug)]
enum Auth {
    Anonymous,
    Pair(String, String),
    Cookie { name: String, cookie: String }, //~ secret-in-debug
    Bearer {
        token: String, //~ secret-in-debug
    },
}

#[derive(Debug)]
struct Hidden {
    token: SecretString,
    cookie: secrecy::SecretString,
    sapisid: Option<SecretString>,
    secret: SecretBox<[u8]>,
}

#[derive(Debug)]
struct Fine {
    key: String,
    keys: Vec<String>,
    monkey: String,
    max_tokens: u32,
    tokenizer: String,
    secretary: String,
}

#[derive(Debug)]
struct Tuple(String, String);

#[derive(Debug)]
enum Tupled {
    Pair(String),
}

struct NoDebug {
    password: String,
    token: String,
}

#[derive(Clone)]
struct OnlyClone {
    token: String,
}

struct ByHand {
    password: String,
}

impl fmt::Debug for ByHand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ByHand").field("password", &"***").finish()
    }
}

//@ file: src/clean.rs
#[derive(Debug)]
struct Plain {
    name: String,
    key: String,
}
