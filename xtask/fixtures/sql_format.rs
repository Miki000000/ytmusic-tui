//@ rules: sql-format
//@ file: src/store.rs
const COOKIE_HOST: &str = ".youtube.com";

fn placeholders(count: usize) -> String {
    vec!["?"; count].join(",")
}

fn injectable(name: &str, id: u32, table: &str) {
    let select = format!("SELECT * FROM t WHERE name = '{name}'"); //~ sql-format
    let positional = format!("SELECT a, b FROM t WHERE id = {}", id); //~ sql-format
    let named = format!("SELECT a FROM t WHERE id = {id}", id = id); //~ sql-format
    let insert = format!("INSERT INTO {table} (a) VALUES (1)"); //~ sql-format
    let update = format!("UPDATE t SET name = '{name}' WHERE id = 1"); //~ sql-format
    let delete = format!("DELETE FROM t WHERE name = '{}'", name); //~ sql-format
    let args = format_args!("SELECT a FROM t WHERE name = '{name}'"); //~ sql-format
    write!(out, "SELECT a FROM t WHERE name = '{name}'"); //~ sql-format
    let multiline = format!( //~ sql-format
        "SELECT a \
         FROM t WHERE name = '{name}'"
    );
    let mixed = format!( //~ sql-format
        "SELECT a FROM t WHERE host = '{COOKIE_HOST}' AND name = '{}'",
        name
    );
    let wrapped = format!("SELECT a FROM t WHERE name IN ({})", join(name)); //~ sql-format
}

fn browser_cookies(names: usize) -> String {
    format!( //~ sql-format
        "SELECT name, value, path, expiry FROM moz_cookies \
         WHERE host = '{COOKIE_HOST}' AND name IN ({})",
        placeholders(names)
    )
}

fn constants(names: usize) {
    let inline = format!("SELECT a FROM t WHERE host = '{COOKIE_HOST}'");
    let positional = format!("SELECT a FROM t WHERE host = '{}'", COOKIE_HOST);
    let method = format!("DELETE FROM t WHERE name IN ({})", self.placeholders(names)); //~ sql-format
    let no_interpolation = format!("SELECT a FROM t WHERE id = ?");
    let escaped = format!("SELECT a FROM t WHERE json LIKE '{{}}'");
}

fn ui_text(source: &str, version: &str, name: &str) {
    let select = format!("Select a track from {source}");
    let update = format!("Update available: {version}");
    let delete = format!("Delete playlist {name}?");
    let upper_prose = format!("Select FROM {source}");
    let from_first = format!("FROM {source} SELECT");
    let insert_alone = format!("INSERT {name}");
    let delete_alone = format!("DELETE {name}");
    let update_alone = format!("UPDATE {name}");
    let lowercase = format!("select * from t where name = '{name}'");
    let word_inside = format!("SELECTED x FROM {name}");
}

fn other_macros(name: &str) {
    println!("SELECT a FROM t WHERE name = '{name}'");
    let plain = "SELECT a FROM t WHERE name = ?";
}

//@ file: src/clean.rs
fn text(name: &str) -> String {
    format!("Delete playlist {name}?")
}
