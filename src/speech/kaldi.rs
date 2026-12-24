//! Reads Kaldi's and `OpenFst`'s binary files: tokens, then values.

use std::path::Path;

use crate::sys::files;

pub type Read<T> = Result<T, String>;

/// The numbers in the file at `path`, written as text.
pub fn numbers(path: &Path) -> Read<Vec<f32>> {
    Ok((files::read(path)?.split_whitespace())
        .filter_map(|x| x.parse().ok())
        .collect())
}

pub struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

/// Values in rows, one after the other.
pub struct Table {
    pub cols: usize,
    pub values: Vec<f32>,
}

/// The sizes of an FST.
pub struct Header {
    pub start: usize,
    pub states: usize,
    pub arcs: usize,
}

const FST: u32 = 2_125_659_606;
const SYMBOLS: u32 = 2_125_658_996;

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    /// Of a file that holds a single value, after the mark of a binary file.
    pub fn of_value(data: &'a [u8]) -> Self {
        Self { data, at: 2 }
    }

    /// Goes right after the next `token`.
    pub fn seek(&mut self, token: &str) -> Read<()> {
        let token = format!("{token} ");
        let next = self.data[self.at..]
            .windows(token.len())
            .position(|window| window == token.as_bytes())
            .ok_or_else(|| format!("no {token}in the model"))?;
        self.at += next + token.len();
        Ok(())
    }

    pub fn bytes<const N: usize>(&mut self) -> Read<[u8; N]> {
        let bytes = (self.data.get(self.at..))
            .and_then(|rest| rest.first_chunk())
            .ok_or("the model is cut short")?;
        self.at += N;
        Ok(*bytes)
    }

    /// An integer, or a size, after the byte that says its width.
    pub fn sized(&mut self) -> Read<usize> {
        let [width] = self.bytes()?;
        if width != 4 {
            return Err(format!("an integer of {width} bytes in the model"));
        }
        self.size()
    }

    #[expect(clippy::cast_possible_truncation, reason = "f32 is precise enough")]
    pub fn double(&mut self) -> Read<f32> {
        Ok(f64::from_le_bytes(self.bytes()?) as f32)
    }

    /// A vector, as a single row, a matrix, or a packed symmetric matrix: the
    /// lower triangle's rows.
    pub fn table(&mut self) -> Read<Table> {
        let kind: [u8; 3] = self.bytes()?;
        let (rows, cols) = match kind[1] {
            b'M' => (self.sized()?, self.sized()?),
            b'V' => (1, self.sized()?),
            b'P' => {
                let side = self.sized()?;
                (1, side * (side + 1) / 2)
            }
            _ => return Err("an unknown matrix in the model".into()),
        };
        let values = (0..rows * cols)
            .map(|_| match kind[0] {
                b'D' => self.double(),
                _ => Ok(f32::from_le_bytes(self.bytes()?)),
            })
            .collect::<Read<_>>()?;
        Ok(Table { cols, values })
    }

    /// The table after `token`.
    pub fn table_at(&mut self, token: &str) -> Read<Table> {
        self.seek(token)?;
        self.table()
    }

    pub fn size(&mut self) -> Read<usize> {
        Ok(u32::from_le_bytes(self.bytes()?) as usize)
    }

    pub fn long(&mut self) -> Read<i64> {
        Ok(i64::from_le_bytes(self.bytes()?))
    }

    fn long_size(&mut self) -> Read<usize> {
        // -1 when unknown, or none.
        Ok(usize::try_from(self.long()?).unwrap_or(0))
    }

    pub fn text(&mut self) -> Read<&'a str> {
        let length = self.size()?;
        let text = (self.data.get(self.at..self.at + length)).ok_or("the model is cut short")?;
        self.at += length;
        std::str::from_utf8(text).map_err(|e| format!("the model's text: {e}"))
    }

    pub fn fst_header(&mut self) -> Read<Header> {
        self.magic(FST)?;
        let _types = (self.text()?, self.text()?);
        let _version_flags_properties = (self.size()?, self.size()?, self.long()?);
        Ok(Header {
            start: self.long_size()?,
            states: self.long_size()?,
            arcs: self.long_size()?,
        })
    }

    /// Each symbol, and its number.
    pub fn symbols(&mut self) -> Read<Vec<(&'a str, usize)>> {
        self.magic(SYMBOLS)?;
        let _name_available = (self.text()?, self.long()?);
        (0..self.long_size()?)
            .map(|_| Ok((self.text()?, self.long_size()?)))
            .collect()
    }

    /// How unlikely each word is, whatever the words before, by its number: the
    /// opposite of a logarithm, infinite for a number that is no word's. After the
    /// symbols of a language model in `OpenFst`'s n-gram format, whose first context
    /// is the empty one.
    pub fn unlikeliness(&mut self) -> Read<Vec<f32>> {
        let [contexts, words, finals] = [self.long_size()?, self.long_size()?, self.long_size()?];
        let bits = |count: usize| count.div_ceil(64) * 8;
        self.at += bits(2 * contexts + 1) + bits(words + contexts + 1) + bits(contexts + 1);
        self.at += 4 * (contexts + 1);
        let mut costs = Self { ..*self };
        costs.at += 4 * (words + (contexts + 1) + finals);
        let mut found = vec![];
        for _ in 0..words {
            let word = self.size()?;
            // In order: a lower one is the next context's.
            if word < found.len().max(1) {
                break;
            }
            found.resize(word, f32::INFINITY);
            found.push(f32::from_le_bytes(costs.bytes()?));
        }
        Ok(found)
    }

    fn magic(&mut self, expected: u32) -> Read<()> {
        if self.size()? == expected as usize {
            Ok(())
        } else {
            Err("the model isn't an OpenFst file".into())
        }
    }
}
