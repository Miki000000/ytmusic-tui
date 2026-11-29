//@ rules: forbidden-error-types
//@ file: src/errors.rs
use std::error;
use std::error::Error;
use std::error::Error as StdError;

fn plain() -> Result<(), Box<dyn Error>> { Ok(()) } //~ forbidden-error-types
fn bounded() -> Result<(), Box<dyn std::error::Error + Send + Sync>> { Ok(()) } //~ forbidden-error-types
fn core_error() -> Result<(), Box<dyn core::error::Error + Send + Sync + 'static>> { Ok(()) } //~ forbidden-error-types
fn reordered() -> Result<(), Box<dyn Send + StdError>> { Ok(()) } //~ forbidden-error-types
type Resultado<T> = Result<T, Box<dyn error::Error>>; //~ forbidden-error-types

fn fine(callback: Box<dyn Fn()>, conversion: Box<dyn From<io::Error>>) {}
fn nested(callback: Box<dyn Fn() -> Result<(), PlayerError>>) {}

mod local {
    trait Error {}

    fn own(err: Box<dyn Error>) {}
}

//@ file: src/stringly.rs
fn string_err() -> Result<(), String> { Ok(()) } //~ forbidden-error-types
fn str_err() -> Result<(), &'static str> { Ok(()) } //~ forbidden-error-types
fn boxed_str() -> Result<(), Box<str>> { Ok(()) } //~ forbidden-error-types
fn arc_str() -> Result<(), std::sync::Arc<str>> { Ok(()) } //~ forbidden-error-types
fn cow_str() -> Result<(), Cow<'static, str>> { Ok(()) } //~ forbidden-error-types
type Res<T> = Result<T, String>; //~ forbidden-error-types

fn stringifying() {
    x.map_err(|e| e.to_string()); //~ forbidden-error-types
    x.map_err(|err| format!("{err}")); //~ forbidden-error-types
    x.map_err(|e| format!("{}", e)); //~ forbidden-error-types
    x.map_err(|e| eyre!(e.to_string())); //~ forbidden-error-types
    x.map_err(|e| { e.to_string() }); //~ forbidden-error-types
    x.map_err(|e| e.wrap_err("context"));
    x.map_err(|e| Error::Io(e));
    x.map_err(|e| format!("failed: {e}")); //~ forbidden-error-types
    x.map_err(|e| eyre!("failed: {e}")); //~ forbidden-error-types
    x.map_err(|e| eyre!("failed: {e:?}")); //~ forbidden-error-types
    x.map_err(|e| anyhow!("failed: {}", e)); //~ forbidden-error-types
    x.map_err(|e| format_err!("failed {:?}: {}", path, e)); //~ forbidden-error-types
    x.map_err(|e| eyre!("failed: {cause}", cause = e)); //~ forbidden-error-types
    x.map_err(|e| Report::msg(format!("failed: {e}"))); //~ forbidden-error-types
    x.map_err(|e| eyre!(e));
    x.map_err(|e| eyre!("failed: {}", other));
    x.map_err(|e| eyre!("failed: {}", e.kind()));
    x.map_err(|e| eyre!("failed: {other}"));
    x.map_err(|e| other.to_string());
    x.map_err(|e| e.to_string_lossy());
    x.map(|e| e.to_string());
}

fn string_ok_side() -> Result<String, PlayerError> { Ok(String::new()) }

//@ file: src/clean.rs
fn typed() -> color_eyre::Result<()> { Ok(()) }
fn report() -> Result<(), color_eyre::Report> { Ok(()) }
fn domain() -> Result<(), PlayerError> { Ok(()) }
fn ok_strings() -> Result<String, PlayerError> { Ok(String::new()) }
