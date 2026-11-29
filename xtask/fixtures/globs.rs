//@ rules: unresolved-glob
//@ file: src/io.rs
use std::fs::*; //~ unresolved-glob
use std::io::prelude::*; //~ unresolved-glob
use std::{collections::*, thread::*}; //~ unresolved-glob
use super::*;

//@ file: src/clean.rs
use std::collections::HashMap;
use crate::state::*;
use super::*;
