//! Reading what the server needs from the operator's own `client_portal.dat`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::Cursor;
use std::path::Path;

use asheron_rs::dat::reader::{SyncDatFileReader, SyncFileRangeReader};
use asheron_rs::dat::{
    CharGenLooks, ClothingTable, DatDatabase, DatDatabaseHeader, DatDirectoryEntry, DatFile,
    DatFileRead, PaletteSet,
};
use gromnie_server_core::looks::tables::{self, Tables};

/// What data files start their header with: "BT".
const DATABASE: u32 = 0x5442;
/// Which data file it is: ACE's `DatDatabaseType.Portal`.
const PORTAL: u32 = 1;
/// What each block of the file starts with: where the next block is.
const BLOCK_POINTER_SIZE: u32 = size_of::<u32>() as u32;
/// The file about character creation. Its first 4 bytes are this ID.
const CHARACTER_GENERATOR: u32 = 0x0E00_0002;
/// More than any file that's read here has: the largest is about 200 KB.
const LARGEST_FILE: u32 = 10_000_000;

struct Portal {
    reader: SyncFileRangeReader<File>,
    block_size: usize,
    files: HashMap<u32, DatDirectoryEntry>,
}

impl Portal {
    fn open(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path).map_err(|err| err.to_string())?;
        let header = DatDatabaseHeader::read(&mut file).map_err(|err| err.to_string())?;
        if (header.file_type, header.data_set) != (DATABASE, PORTAL) {
            return Err("it isn't a client_portal.dat".into());
        }
        // asheron-rs would panic or never finish.
        if header.block_size <= BLOCK_POINTER_SIZE {
            return Err("it's damaged: it has blocks without contents".into());
        }
        let database = DatDatabase::read(&mut file).map_err(|err| err.to_string())?;
        let files = database.list_files(true).map_err(|err| err.to_string())?;
        Ok(Self {
            reader: SyncFileRangeReader::new(file),
            block_size: database.header.block_size as usize,
            files: files.into_iter().map(|f| (f.object_id, f)).collect(),
        })
    }

    fn read(&mut self, id: u32) -> Result<Vec<u8>, String> {
        let entry = self.files.get(&id);
        let entry = entry.ok_or_else(|| format!("it has no file 0x{id:08X}"))?;
        if entry.file_size > LARGEST_FILE {
            return Err(format!("the file 0x{id:08X} in it is too large"));
        }
        SyncDatFileReader::new(entry.file_size as usize, self.block_size)
            .and_then(|mut reader| reader.read_file(&mut self.reader, entry.file_offset))
            .map_err(|err| format!("the file 0x{id:08X} in it: {err}"))
    }

    fn parse<T: DatFileRead>(&mut self, id: u32) -> Result<T, String> {
        let bytes = self.read(id)?;
        let file = DatFile::<T>::read(&mut Cursor::new(bytes));
        file.map(|file| file.inner)
            .map_err(|err| format!("the file 0x{id:08X} in it: {err}"))
    }
}

/// What players can look like.
pub fn looks(client_portal: &Path) -> Result<Tables, String> {
    let mut portal = Portal::open(client_portal)?;
    let bytes = portal.read(CHARACTER_GENERATOR)?;
    let mut reader = Cursor::new(bytes);
    reader.set_position(4);
    let looks = CharGenLooks::read(&mut reader).map_err(|err| err.to_string())?;
    let portal = RefCell::new(portal);
    tables::from_data_file(
        &looks,
        |id| portal.borrow_mut().parse::<PaletteSet>(id),
        |id| portal.borrow_mut().parse::<ClothingTable>(id),
    )
}
