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
fn nested(callback: Box<dyn Fn() -> Result<(), String>>) {}

mod local {
    trait Error {}

    fn own(err: Box<dyn Error>) {}
}
