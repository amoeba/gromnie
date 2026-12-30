//! Reading what the server needs from the files of the operator's own client.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::ops::RangeInclusive;
use std::path::Path;

use asheron_rs::dat::reader::{SyncDatFileReader, SyncFileRangeReader};
use asheron_rs::dat::{
    CharGenLooks, ClothingTable, DatDatabase, DatDatabaseHeader, DatDirectoryEntry, DatFile,
    DatFileRead, EnvCell, PaletteSet,
};
use gromnie_server_core::looks::tables::{self, Tables};
use gromnie_server_core::rooms::{AllRooms, Rooms};

/// What data files start their header with: "BT".
const DATABASE: u32 = 0x5442;
/// Which data file it is: ACE's `DatDatabaseType.Portal`.
const PORTAL: u32 = 1;
/// The same for `DatDatabaseType.Cell`.
const CELL: u32 = 2;
/// What each block of the file starts with: where the next block is.
const BLOCK_POINTER_SIZE: u32 = size_of::<u32>() as u32;
/// The file about character creation. Its first 4 bytes are this ID.
const CHARACTER_GENERATOR: u32 = 0x0E00_0002;
/// More than any file that's read here has: the largest is about 200 KB.
const LARGEST_FILE: u32 = 10_000_000;
/// The numbers of rooms in a landblock. Its other files are about the land.
const ROOMS: RangeInclusive<u32> = 0x100..=0xFFFD;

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

struct DataFile {
    reader: SyncFileRangeReader<File>,
    block_size: usize,
    files: HashMap<u32, DatDirectoryEntry>,
}

impl DataFile {
    /// `name` is what the client calls this kind of data file.
    fn open(path: &Path, kind: u32, name: &str) -> Result<Self, String> {
        let mut file = File::open(path).map_err(|err| err.to_string())?;
        let header = DatDatabaseHeader::read(&mut file).map_err(|err| err.to_string())?;
        if (header.file_type, header.data_set) != (DATABASE, kind) {
            return Err(format!("it isn't a {name}"));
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

    fn parse<T: DatFileRead>(&mut self, id: u32) -> Result<T, String> {
        let bytes = self.read(id)?;
        let file = DatFile::<T>::read(&mut Cursor::new(bytes));
        file.map(|file| file.inner)
            .map_err(|err| format!("the file 0x{id:08X} in it: {err}"))
    }
}

/// What players can look like, also with clothes on. `items` has the clothing IDs of those and of
/// what has such a file without being worn, such as some chests.
pub fn looks(client_portal: &Path, items: &BTreeSet<u32>) -> Result<Tables, String> {
    let mut portal = DataFile::open(client_portal, PORTAL, "client_portal.dat")?;
    let bytes = portal.read(CHARACTER_GENERATOR)?;
    let mut reader = Cursor::new(bytes);
    reader.set_position(4);
    let looks = CharGenLooks::read(&mut reader).map_err(|err| err.to_string())?;
    let portal = RefCell::new(portal);
    tables::from_data_file(
        &looks,
        items,
        |id| portal.borrow_mut().parse::<PaletteSet>(id),
        |id| portal.borrow_mut().parse::<ClothingTable>(id),
    )
}

/// Which rooms can be seen from which.
pub fn rooms(client_cell: &Path) -> Result<AllRooms, String> {
    let mut cells = DataFile::open(client_cell, CELL, "client_cell_1.dat")?;
    let ids = cells.files.keys().copied();
    let mut ids: Vec<u32> = ids.filter(|id| ROOMS.contains(&(id & 0xFFFF))).collect();
    if ids.is_empty() {
        return Err("it has no rooms".into());
    }
    ids.sort_unstable();
    let mut all = AllRooms::new();
    for landblock in ids.chunk_by(|a, b| a >> 16 == b >> 16) {
        let mut rooms = Vec::new();
        for id in landblock {
            let room: EnvCell = cells.parse(*id)?;
            rooms.push((*id as u16, room.is_seen_outside(), room.visible_cells));
        }
        all.insert((landblock[0] >> 16) as u16, Rooms::new(rooms));
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK_SIZE: usize = 64;
    const ROOT_BRANCHES: usize = 62;
    const SKINS: u32 = 0x0F00_0001;
    const HAIR_COLORS: u32 = 0x0F00_0002;
    const HAT: u32 = 0x1000_0001;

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
    fn data_file(kind: u32, files: &[(u32, Vec<u8>)]) -> Vec<u8> {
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
        add(&mut header, &[DATABASE, BLOCK_SIZE as u32, 0, kind]);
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

    /// A hat that covers the head of this setup in one color.
    fn hat(setup: u32) -> (u32, Vec<u8>) {
        let mut contents = Vec::new();
        // One setup, with one part that has one texture
        add(&mut contents, &[HAT, 1, setup, 1]);
        add(
            &mut contents,
            &[16, 0x0100_0007, 1, 0x0500_0001, 0x0500_0002],
        );
        // One color, from one palette set, for one range of colors
        add(&mut contents, &[1, 2, 0, 1, 1, 80, 96, HAIR_COLORS]);
        (HAT, contents)
    }

    /// Every heritage and gender, with a hat, and one color of hair and of eyes. The base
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
                contents.extend([0; 3]); // Faces
                contents.extend([1, 1, b'C']); // One hat, and its name
                add(&mut contents, &[HAT, 0]);
                contents.extend([0; 4]); // Other clothes, and their colors
            }
        }
        (CHARACTER_GENERATOR, contents)
    }

    fn import<T>(
        name: &str,
        data: &[u8],
        read: impl FnOnce(&Path) -> Result<T, String>,
    ) -> Result<T, String> {
        let name = format!("gromnie-import-{name}-{}.dat", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, data).unwrap();
        let found = read(&path);
        std::fs::remove_file(path).unwrap();
        found
    }

    fn all_looks(client_portal: &Path) -> Result<Tables, String> {
        looks(client_portal, &BTreeSet::from([HAT]))
    }

    #[test]
    fn looks_are_read_from_a_data_file() {
        // More than a block
        let skins: Vec<u32> = (0x0400_0100..0x0400_0140).collect();
        let files = [
            character_generator(),
            palette_set(SKINS, &skins),
            palette_set(HAIR_COLORS, &[0x0400_0200]),
            hat(0x0200_0001),
        ];
        let tables = import("whole", &data_file(PORTAL, &files), all_looks).unwrap();
        let hat = &tables.clothing[&HAT];
        assert_eq!(hat.fits[&0x0200_0001].parts, [(16, 0x0100_0007)]);
        let textures = &hat.fits[&0x0200_0001].textures;
        assert_eq!(textures, &[(16, 0x0500_0001, 0x0500_0002)]);
        assert_eq!(hat.colors[&2].dyes[0].palettes, [0x0400_0200]);
        assert_eq!(tables.looks.len(), 26);
        for ((heritage, gender), table) in tables.looks {
            assert_eq!(table.base_palette, heritage * 10 + gender);
            assert_eq!(table.skins, skins);
            assert_eq!(table.hair_colors, [[0x0400_0200]]);
            assert_eq!(table.eye_colors, [0x0400_0009]);
        }
    }

    #[test]
    fn missing_files_are_named() {
        let files = [character_generator(), palette_set(SKINS, &[1])];
        let err = import("missing", &data_file(PORTAL, &files), all_looks).unwrap_err();
        assert!(err.contains("0x0F000002"), "{err}");
    }

    #[test]
    fn directories_that_contain_themselves_are_refused() {
        let mut data = data_file(PORTAL, &[character_generator()]);
        let root = data[0x160..0x164].to_vec();
        let start = u32::from_le_bytes([root[0], root[1], root[2], root[3]]) as usize;
        data[start + 4..start + 8].copy_from_slice(&root); // The first branch
        let err = import("loop", &data, all_looks).unwrap_err();
        assert!(err.contains("circles"), "{err}");
    }

    /// A room with a surface and a portal.
    fn room(id: u32, flags: u32, sees: &[u16]) -> (u32, Vec<u8>) {
        let mut contents = Vec::new();
        add(&mut contents, &[id, flags, id]);
        contents.extend([1, 1]);
        contents.extend((sees.len() as u16).to_le_bytes());
        contents.extend([0; 2 + 4 + 28 + 8]); // Up to the portal
        contents.extend(sees.iter().flat_map(|room| room.to_le_bytes()));
        (id, contents)
    }

    #[test]
    fn rooms_are_read_from_a_data_file() {
        let land = (0x0107_FFFF, vec![1, 2, 3]);
        let files = [
            room(0x0107_0100, 0, &[0x101, 0x102]),
            room(0x0107_0101, 1, &[0x100]),
            land,
            room(0xA9B4_0100, 0, &[]),
        ];
        let all = import("rooms", &data_file(CELL, &files), rooms).unwrap();
        let first = [
            (0x100, false, vec![0x101, 0x102]),
            (0x101, true, vec![0x100]),
        ];
        let second = [(0x100, false, vec![])];
        let expected = [(0x0107, Rooms::new(first)), (0xA9B4, Rooms::new(second))];
        assert_eq!(all, expected.into());
    }

    #[test]
    fn other_data_files_have_no_rooms() {
        let portal = data_file(PORTAL, &[character_generator()]);
        let err = import("portal", &portal, rooms).unwrap_err();
        assert!(err.contains("client_cell_1.dat"), "{err}");
        let err = import("land", &data_file(CELL, &[(0xFFFF, vec![0])]), rooms).unwrap_err();
        assert!(err.contains("no rooms"), "{err}");
        let (id, mut contents) = room(0x0107_0100, 0, &[0x101]);
        contents.pop();
        let err = import("short", &data_file(CELL, &[(id, contents)]), rooms).unwrap_err();
        assert!(err.contains("0x01070100"), "{err}");
    }
}
