//! Reading what the server needs from the operator's own `client_portal.dat`.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use asheron_rs::dat::reader::{SyncDatFileReader, SyncFileRangeReader};
use asheron_rs::dat::{
    CharGenLooks, DatDatabase, DatDatabaseHeader, DatDirectoryEntry, DatFile, PaletteSet,
};
use gromnie_server_core::looks::tables::{self, LookTables};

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

/// Refuses to go to the same place twice. asheron-rs goes to each block of the
/// directories once, and would never finish if they contained themselves.
struct Once<R> {
    inner: R,
    visited: HashSet<u64>,
}

impl<R: Read> Read for Once<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buffer)
    }
}

impl<R: Seek> Seek for Once<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let place = self.inner.seek(to)?;
        match self.visited.insert(place) {
            true => Ok(place),
            false => Err(io::Error::other(
                "it's damaged: its directories go in circles",
            )),
        }
    }
}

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
        let mut once = Once {
            inner: &mut file,
            visited: HashSet::new(),
        };
        let database = DatDatabase::read(&mut once).map_err(|err| err.to_string())?;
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

    fn palette_set(&mut self, id: u32) -> Result<PaletteSet, String> {
        let bytes = self.read(id)?;
        let file = DatFile::<PaletteSet>::read(&mut Cursor::new(bytes));
        file.map(|file| file.inner)
            .map_err(|err| format!("the palettes 0x{id:08X}: {err}"))
    }
}

/// What players can look like.
pub fn looks(client_portal: &Path) -> Result<LookTables, String> {
    let mut portal = Portal::open(client_portal)?;
    let bytes = portal.read(CHARACTER_GENERATOR)?;
    let mut reader = Cursor::new(bytes);
    reader.set_position(4);
    let looks = CharGenLooks::read(&mut reader).map_err(|err| err.to_string())?;
    tables::from_data_file(&looks, |id| portal.palette_set(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK_SIZE: usize = 64;
    const ROOT_BRANCHES: usize = 62;
    const SKINS: u32 = 0x0F00_0001;
    const HAIR_COLORS: u32 = 0x0F00_0002;

    fn add(bytes: &mut Vec<u8>, values: &[u32]) {
        bytes.extend(values.iter().flat_map(|value| value.to_le_bytes()));
    }

    /// Add `contents` in blocks, the last one first. Returns where it starts.
    fn add_blocks(file: &mut Vec<u8>, contents: &[u8]) -> u32 {
        let mut next = 0;
        for chunk in contents.chunks(BLOCK_SIZE - 4).rev() {
            let start = file.len();
            add(file, &[next]);
            file.extend(chunk);
            file.resize(start + BLOCK_SIZE, 0);
            next = start as u32;
        }
        next
    }

    /// A data file with these files, by ID.
    fn data_file(files: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut data = vec![0; 0x400];
        let mut directory = Vec::new();
        add(&mut directory, &[0; ROOT_BRANCHES]);
        add(&mut directory, &[files.len() as u32]);
        for (id, contents) in files {
            let start = add_blocks(&mut data, contents);
            add(
                &mut directory,
                &[0, *id, start, contents.len() as u32, 0, 0],
            );
        }
        directory.resize(0x6B4, 0);
        let root = add_blocks(&mut data, &directory);
        let mut header = Vec::new();
        add(&mut header, &[DATABASE, BLOCK_SIZE as u32, 0, PORTAL]);
        add(&mut header, &[0, 0, 0, 0, root]);
        data[0x140..][..header.len()].copy_from_slice(&header);
        data
    }

    fn palette_set(id: u32, palettes: &[u32]) -> (u32, Vec<u8>) {
        let mut contents = Vec::new();
        add(&mut contents, &[id, palettes.len() as u32]);
        add(&mut contents, palettes);
        (id, contents)
    }

    /// Every heritage and gender, with one color of hair and of eyes. The base
    /// palette says whose it is.
    fn character_generator() -> (u32, Vec<u8>) {
        let mut contents = Vec::new();
        add(&mut contents, &[CHARACTER_GENERATOR; 2]);
        contents.extend([0, 0, 13]); // Starting areas, an unknown byte, heritages
        for heritage in 1..=13 {
            add(&mut contents, &[heritage]);
            contents.extend([1, b'H']); // Name
            add(&mut contents, &[0; 5]);
            contents.extend([0; 5]); // Areas, skills, templates, an unknown byte
            contents.push(2);
            for gender in 1..=2 {
                add(&mut contents, &[gender]);
                contents.extend([1, b'G']);
                add(&mut contents, &[100, 0, 0, 0, heritage * 10 + gender]);
                add(&mut contents, &[SKINS, 0, 0, 0]);
                contents.resize(contents.len().next_multiple_of(4), 0);
                contents.extend([0x11, 0, 0, 0]); // An empty description
                contents.push(1);
                add(&mut contents, &[HAIR_COLORS]);
                contents.push(0); // Hair styles
                contents.push(1);
                add(&mut contents, &[0x0400_0009]); // Color of the eyes
                contents.extend([0; 8]); // Faces and clothes
            }
        }
        (CHARACTER_GENERATOR, contents)
    }

    fn import(name: &str, data: &[u8]) -> Result<LookTables, String> {
        let name = format!("gromnie-import-{name}-{}.dat", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, data).unwrap();
        let tables = looks(&path);
        std::fs::remove_file(path).unwrap();
        tables
    }

    #[test]
    fn looks_are_read_from_a_data_file() {
        // More than a block
        let skins: Vec<u32> = (0x0400_0100..0x0400_0140).collect();
        let files = [
            character_generator(),
            palette_set(SKINS, &skins),
            palette_set(HAIR_COLORS, &[0x0400_0200]),
        ];
        let tables = import("whole", &data_file(&files)).unwrap();
        assert_eq!(tables.len(), 26);
        for ((heritage, gender), table) in tables {
            assert_eq!(table.base_palette, heritage * 10 + gender);
            assert_eq!(table.skins, skins);
            assert_eq!(table.hair_colors, [[0x0400_0200]]);
            assert_eq!(table.eye_colors, [0x0400_0009]);
        }
    }

    #[test]
    fn missing_files_are_named() {
        let files = [character_generator(), palette_set(SKINS, &[1])];
        let err = import("missing", &data_file(&files)).unwrap_err();
        assert!(err.contains("0x0F000002"), "{err}");
    }

    #[test]
    fn directories_that_contain_themselves_are_refused() {
        let mut data = data_file(&[character_generator()]);
        let root = data[0x160..0x164].to_vec();
        let start = u32::from_le_bytes([root[0], root[1], root[2], root[3]]) as usize;
        data[start + 4..start + 8].copy_from_slice(&root); // The first branch
        let err = import("loop", &data).unwrap_err();
        assert!(err.contains("circles"), "{err}");
    }
}
