//! The Wasm module's functions.
//!
//! A caller asks [`words_input`] for room, writes its bytes there and calls
//! the function they are for. A call returns 0 and leaves its answer in the
//! output, or returns 1 and leaves the reason there as text;
//! [`words_output`] and [`words_output_len`] say where it is. The next call
//! may move or replace both buffers, so the caller copies what it needs.
//!
//! Nothing here keeps a text between calls, so calls for different texts may
//! interleave while the caller waits for its reads.

// `no_mangle` gives the functions their names in the module; no function
// here dereferences a pointer.
#![allow(unsafe_code)]

use std::cell::RefCell;

use bookclerk_text_model::text::Role;

use crate::model::{Loading, SearchModel, WordsError};

/// Bytes of the text length that starts the input of [`words_vector`].
const LENGTH_BYTES: usize = 4;

/// The part of a model [`words_load`] takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// `model.json`; answers the other files' names as JSON. Starts over.
    Manifest,
    /// The start of the base rows; answers their head's length as text.
    RowsStart,
    /// The base rows' head.
    RowsHead,
    /// The tokenizer.
    Tokenizer,
    /// The graph.
    Graph,
    /// Nothing: every part is in, so the model can run.
    Finish,
}

impl Part {
    /// The part a number stands for.
    fn parse(number: u32) -> Option<Self> {
        Some(match number {
            0 => Self::Manifest,
            1 => Self::RowsStart,
            2 => Self::RowsHead,
            3 => Self::Tokenizer,
            4 => Self::Graph,
            5 => Self::Finish,
            _ => return None,
        })
    }
}

/// What a text is to the model, by number: 0 search words, 1 a text to be
/// found.
fn role(number: u32) -> Result<Role, WordsError> {
    match number {
        0 => Ok(Role::Query),
        1 => Ok(Role::Document),
        _ => Err(WordsError::Input),
    }
}

/// Everything the module holds between calls.
#[derive(Debug, Default)]
struct State {
    /// What the caller wrote for the next call.
    input: Vec<u8>,
    /// What the last call answered.
    output: Vec<u8>,
    /// The model while its files come in.
    loading: Option<Loading>,
    /// The model once it can run.
    model: Option<SearchModel>,
}

thread_local! {
    /// The module's state. A Wasm module has one thread.
    static STATE: RefCell<State> = RefCell::new(State::default());
}

impl State {
    /// Takes one part of a model.
    fn load(&mut self, part: Part, input: Vec<u8>) -> Result<Vec<u8>, WordsError> {
        let mut answer = Vec::new();
        if part == Part::Manifest {
            self.model = None;
            let loading = Loading::new(&input)?;
            answer = json(&loading.files())?;
            self.loading = Some(loading);
            return Ok(answer);
        }
        if part == Part::Finish {
            let loading = self.loading.take();
            let loading = loading.ok_or(WordsError::NotLoaded("description"))?;
            self.model = Some(loading.finish()?);
            return Ok(answer);
        }
        let loading = self
            .loading
            .as_mut()
            .ok_or(WordsError::NotLoaded("description"))?;
        match part {
            Part::RowsStart => answer = loading.head_bytes(&input)?.to_string().into_bytes(),
            Part::RowsHead => loading.rows(&input)?,
            Part::Tokenizer => loading.tokenizer(input)?,
            Part::Graph => loading.graph(input)?,
            Part::Manifest | Part::Finish => {}
        }
        Ok(answer)
    }

    /// The loaded model.
    fn model(&self) -> Result<&SearchModel, WordsError> {
        self.model
            .as_ref()
            .ok_or(WordsError::NotLoaded("last part"))
    }

    /// The blocks the text in the input needs, as JSON.
    fn plan(&self, role: Role, input: &[u8]) -> Result<Vec<u8>, WordsError> {
        let text = std::str::from_utf8(input).map_err(|_| WordsError::Input)?;
        json(&self.model()?.plan(text, role)?)
    }

    /// The vector of the text in the input, as little-endian floats.
    fn vector(&self, role: Role, input: &[u8]) -> Result<Vec<u8>, WordsError> {
        let (length, rest) = input
            .split_first_chunk::<LENGTH_BYTES>()
            .ok_or(WordsError::Input)?;
        let length = usize::try_from(u32::from_le_bytes(*length)).map_err(|_| WordsError::Input)?;
        let (text, blocks) = rest.split_at_checked(length).ok_or(WordsError::Input)?;
        let text = std::str::from_utf8(text).map_err(|_| WordsError::Input)?;
        let vector = self.model()?.vector(text, role, blocks)?;
        Ok(vector.iter().flat_map(|n| n.to_le_bytes()).collect())
    }
}

/// `value` as JSON.
fn json(value: &impl serde::Serialize) -> Result<Vec<u8>, WordsError> {
    serde_json::to_vec(value).map_err(|_| WordsError::Input)
}

/// Runs a call over the input and leaves its answer in the output.
fn answer(call: impl FnOnce(&mut State, Vec<u8>) -> Result<Vec<u8>, WordsError>) -> u32 {
    STATE.with_borrow_mut(|state| {
        let input = std::mem::take(&mut state.input);
        let (status, output) = match call(state, input) {
            Ok(output) => (0, output),
            Err(error) => (1, error.to_string().into_bytes()),
        };
        state.output = output;
        status
    })
}

/// Makes room for the next call's input.
///
/// # Arguments
///
/// * `length` - Bytes the caller will write.
///
/// # Returns
///
/// Where to write them.
#[no_mangle]
pub extern "C" fn words_input(length: usize) -> *mut u8 {
    STATE.with_borrow_mut(|state| {
        state.input = vec![0; length];
        state.input.as_mut_ptr()
    })
}

/// Where the last call's answer starts.
#[no_mangle]
pub extern "C" fn words_output() -> *const u8 {
    STATE.with_borrow(|state| state.output.as_ptr())
}

/// Bytes of the last call's answer.
#[no_mangle]
pub extern "C" fn words_output_len() -> usize {
    STATE.with_borrow(|state| state.output.len())
}

/// Takes one part of a model from the input: 0 `model.json`, 1 the first
/// 16 bytes of the base rows, 2 their head, 3 the tokenizer, 4 the graph,
/// 5 nothing, to finish.
///
/// # Returns
///
/// 0, or 1 when the part was refused.
#[no_mangle]
pub extern "C" fn words_load(part: u32) -> u32 {
    answer(|state, input| {
        let part = Part::parse(part).ok_or(WordsError::Input)?;
        state.load(part, input)
    })
}

/// Answers the blocks of the base rows the text in the input needs, as JSON
/// `[{"offset", "bytes"}]`. `as_role` is 0 for search words, 1 for a text to
/// be found.
///
/// # Returns
///
/// 0, or 1 when there is no model, no such role or the input is not UTF-8.
#[no_mangle]
pub extern "C" fn words_plan(as_role: u32) -> u32 {
    answer(|state, input| state.plan(role(as_role)?, &input))
}

/// Answers a text's vector as little-endian 32-bit floats. The input is the
/// text's length in bytes as a little-endian `u32`, the text, then the
/// blocks [`words_plan`] named for the same role, in its order.
///
/// # Returns
///
/// 0, or 1 when the input is not that or the model fails.
#[no_mangle]
pub extern "C" fn words_vector(as_role: u32) -> u32 {
    answer(|state, input| state.vector(role(as_role)?, &input))
}
