//! ISAAC key generator, as used by Ashen/Asheron's Call packets.
//! Matches ACE.Common.Cryptography.ISAAC byte for byte.

pub struct ISAAC {
    mm: [u32; 256],
    rand_rsl: [u32; 256],
    offset: u32,
    a: u32,
    b: u32,
    c: u32,
}

impl ISAAC {
    pub fn new(seed: u32) -> Self {
        let mut isaac = ISAAC {
            mm: [0u32; 256],
            rand_rsl: [0u32; 256],
            offset: 255u32,
            a: 0,
            b: 0,
            c: 0,
        };
        isaac.initialize(seed.to_le_bytes());
        isaac
    }

    pub fn next_key(&mut self) -> u32 {
        let issac_value = self.rand_rsl[self.offset as usize];
        if self.offset > 0 {
            self.offset -= 1;
        } else {
            self.isaac_scramble();
            self.offset = 255u32;
        }
        issac_value
    }

    fn initialize(&mut self, key_bytes: [u8; 4]) {
        self.mm = [0u32; 256];
        self.rand_rsl = [0u32; 256];

        let mut abcdefgh = [0x9E37_79B9u32; 8];

        for _ in 0..4 {
            Self::shuffle(&mut abcdefgh);
        }

        for i in 0..2 {
            let mut j = 0;
            while j < 256 {
                for (k, slot) in abcdefgh.iter_mut().enumerate() {
                    *slot = slot.wrapping_add(if i < 1 {
                        self.rand_rsl[j + k]
                    } else {
                        self.mm[j + k]
                    });
                }
                Self::shuffle(&mut abcdefgh);
                self.mm[j..(j + 8)].copy_from_slice(&abcdefgh);
                j += 8;
            }
        }

        self.a = u32::from_le_bytes(key_bytes);
        self.b = self.a;
        self.c = self.a;

        self.isaac_scramble();
    }

    fn isaac_scramble(&mut self) {
        self.c = self.c.wrapping_add(1);
        self.b = self.b.wrapping_add(self.c);
        for i in 0..256usize {
            let x = self.mm[i];
            match i & 3 {
                0 => self.a ^= self.a << 0x0D,
                1 => self.a ^= self.a >> 0x06,
                2 => self.a ^= self.a << 0x02,
                _ => self.a ^= self.a >> 0x10,
            }
            self.a = self.a.wrapping_add(self.mm[(i + 128) & 0xFF]);
            let y = self.mm[(x >> 2) as usize & 0xFF]
                .wrapping_add(self.a)
                .wrapping_add(self.b);
            self.mm[i] = y;
            self.b = self.mm[(y >> 10) as usize & 0xFF].wrapping_add(x);
            self.rand_rsl[i] = self.b;
        }
    }

    fn shuffle(x: &mut [u32; 8]) {
        x[0] ^= x[1] << 0x0B;
        x[3] = x[3].wrapping_add(x[0]);
        x[1] = x[1].wrapping_add(x[2]);
        x[1] ^= x[2] >> 0x02;
        x[4] = x[4].wrapping_add(x[1]);
        x[2] = x[2].wrapping_add(x[3]);
        x[2] ^= x[3] << 0x08;
        x[5] = x[5].wrapping_add(x[2]);
        x[3] = x[3].wrapping_add(x[4]);
        x[3] ^= x[4] >> 0x10;
        x[6] = x[6].wrapping_add(x[3]);
        x[4] = x[4].wrapping_add(x[5]);
        x[4] ^= x[5] << 0x0A;
        x[7] = x[7].wrapping_add(x[4]);
        x[5] = x[5].wrapping_add(x[6]);
        x[5] ^= x[6] >> 0x04;
        x[0] = x[0].wrapping_add(x[5]);
        x[6] = x[6].wrapping_add(x[7]);
        x[6] ^= x[7] << 0x08;
        x[1] = x[1].wrapping_add(x[6]);
        x[7] = x[7].wrapping_add(x[0]);
        x[7] ^= x[0] >> 0x09;
        x[2] = x[2].wrapping_add(x[7]);
        x[0] = x[0].wrapping_add(x[1]);
    }
}
