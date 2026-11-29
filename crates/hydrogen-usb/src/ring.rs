//! xHCI rings: 16-byte TRBs in one page, a link back to the start, and the cycle bit that tells
//! the controller (or us) which entries are new.

/// Entries per ring: one 4 KiB page.
pub const SIZE: usize = 256;

pub const NORMAL: u32 = 1;
pub const SETUP: u32 = 2;
pub const DATA: u32 = 3;
pub const STATUS: u32 = 4;
pub const LINK: u32 = 6;
pub const ENABLE_SLOT: u32 = 9;
pub const ADDRESS_DEVICE: u32 = 11;
pub const CONFIGURE_ENDPOINT: u32 = 12;
pub const EVALUATE_CONTEXT: u32 = 13;
pub const NO_OP_COMMAND: u32 = 23;
pub const TRANSFER_EVENT: u32 = 32;
pub const COMMAND_COMPLETION: u32 = 33;
pub const PORT_STATUS_CHANGE: u32 = 34;

pub const SUCCESS: u8 = 1;
pub const SHORT_PACKET: u8 = 13;

const CYCLE: u32 = 1;
const TOGGLE_CYCLE: u32 = 1 << 1;
const INTERRUPT_ON_COMPLETION: u32 = 1 << 5;
const IMMEDIATE_DATA: u32 = 1 << 6;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Trb {
    pub parameter: u64,
    pub status: u32,
    pub control: u32,
}

impl Trb {
    pub fn kind(&self) -> u32 {
        (self.control >> 10) & 0x3f
    }
    pub fn cycle(&self) -> bool {
        self.control & CYCLE != 0
    }
    /// Completion code of an event.
    pub fn code(&self) -> u8 {
        (self.status >> 24) as u8
    }
    /// Slot of an event.
    pub fn slot(&self) -> u8 {
        (self.control >> 24) as u8
    }
    /// Endpoint (DCI) of a transfer event.
    pub fn endpoint(&self) -> u8 {
        ((self.control >> 16) & 0x1f) as u8
    }
    /// Bytes not transferred, for a transfer event.
    pub fn residue(&self) -> u32 {
        self.status & 0x00ff_ffff
    }
    /// Port of a port status change event.
    pub fn port(&self) -> u8 {
        (self.parameter >> 24) as u8
    }

    fn with(kind: u32, parameter: u64, status: u32, flags: u32) -> Self {
        Trb { parameter, status, control: kind << 10 | flags }
    }

    pub fn enable_slot() -> Self {
        Self::with(ENABLE_SLOT, 0, 0, 0)
    }
    pub fn no_op_command() -> Self {
        Self::with(NO_OP_COMMAND, 0, 0, 0)
    }
    pub fn address_device(input_context: u64, slot: u8) -> Self {
        Self::with(ADDRESS_DEVICE, input_context, 0, (slot as u32) << 24)
    }
    pub fn configure_endpoint(input_context: u64, slot: u8) -> Self {
        Self::with(CONFIGURE_ENDPOINT, input_context, 0, (slot as u32) << 24)
    }
    pub fn evaluate_context(input_context: u64, slot: u8) -> Self {
        Self::with(EVALUATE_CONTEXT, input_context, 0, (slot as u32) << 24)
    }

    /// The three stages of a control request; `buffer` receives (or holds) `length` bytes.
    pub fn control(request: Request, buffer: u64) -> [Self; 3] {
        let input = request.kind & 0x80 != 0;
        let setup = request.kind as u64
            | (request.request as u64) << 8
            | (request.value as u64) << 16
            | (request.index as u64) << 32
            | (request.length as u64) << 48;
        let stage = match (request.length, input) {
            (0, _) => 0,
            (_, false) => 2,
            (_, true) => 3,
        };
        let dir_in = (input as u32) << 16;
        [
            Self::with(SETUP, setup, 8, IMMEDIATE_DATA | stage << 16),
            Self::with(DATA, buffer, request.length as u32, dir_in),
            // the status stage goes the other way (IN when there is no data stage)
            Self::with(STATUS, 0, 0, INTERRUPT_ON_COMPLETION | if request.length == 0 || !input { 1 << 16 } else { 0 }),
        ]
    }

    /// One transfer on an interrupt or bulk endpoint, announced by an event when complete.
    pub fn normal(buffer: u64, length: u32) -> Self {
        Self::with(NORMAL, buffer, length, INTERRUPT_ON_COMPLETION)
    }
}

/// A standard USB control request (the 8-byte setup packet).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Request {
    pub kind: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

impl Request {
    pub fn get_descriptor(kind: u8, index: u8, length: u16) -> Self {
        Request { kind: 0x80, request: 6, value: (kind as u16) << 8 | index as u16, index: 0, length }
    }
    pub fn set_configuration(value: u8) -> Self {
        Request { kind: 0, request: 9, value: value as u16, index: 0, length: 0 }
    }
    /// HID class request: 0 = boot protocol.
    pub fn set_protocol(interface: u8, protocol: u16) -> Self {
        Request { kind: 0x21, request: 0x0b, value: protocol, index: interface as u16, length: 0 }
    }
    /// HID class request: report only on change.
    pub fn set_idle(interface: u8) -> Self {
        Request { kind: 0x21, request: 0x0a, value: 0, index: interface as u16, length: 0 }
    }
}

/// A ring we write and the controller reads (commands, transfers). `base` is the bus address of
/// the page; the caller copies each returned TRB to `base + 16 * index`.
pub struct Producer {
    base: u64,
    next: usize,
    cycle: bool,
}

impl Producer {
    pub fn new(base: u64) -> Self {
        Producer { base, next: 0, cycle: true }
    }

    /// Bus address and cycle bit the controller starts with.
    pub fn start(&self) -> u64 {
        self.base | CYCLE as u64
    }

    /// Stamp `trb` with the cycle bit and place it. Returns what to write where: the TRB at its
    /// index, then possibly a link TRB at the last index (when the ring wraps). Also returns
    /// the bus address of the TRB (which command or transfer events refer to).
    pub fn push(&mut self, mut trb: Trb) -> (u64, [(usize, Trb); 2], usize) {
        trb.control = (trb.control & !CYCLE) | self.cycle as u32;
        let at = self.next;
        let address = self.base + (at * 16) as u64;
        let mut writes = [(at, trb), (0, Trb::default())];
        let mut count = 1;
        self.next += 1;
        if self.next == SIZE - 1 {
            let link = Trb { parameter: self.base, status: 0, control: LINK << 10 | TOGGLE_CYCLE | self.cycle as u32 };
            writes[1] = (SIZE - 1, link);
            count = 2;
            self.next = 0;
            self.cycle = !self.cycle;
        }
        (address, writes, count)
    }
}

/// The event ring we read. `base` is the bus address of its single segment.
pub struct Consumer {
    base: u64,
    next: usize,
    cycle: bool,
}

impl Consumer {
    pub fn new(base: u64) -> Self {
        Consumer { base, next: 0, cycle: true }
    }

    /// Is `trb` (read from the current position) new?
    pub fn is_new(&self, trb: &Trb) -> bool {
        trb.cycle() == self.cycle
    }

    /// Index to read next.
    pub fn position(&self) -> usize {
        self.next
    }

    /// Step past the current entry. Returns the value for the controller's dequeue register.
    pub fn advance(&mut self) -> u64 {
        self.next += 1;
        if self.next == SIZE {
            self.next = 0;
            self.cycle = !self.cycle;
        }
        // bit 3: "event handler busy" is cleared by writing 1
        (self.base + (self.next * 16) as u64) | 1 << 3
    }
}
