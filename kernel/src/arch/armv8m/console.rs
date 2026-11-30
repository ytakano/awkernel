//! Console on a CMSDK APB UART.

use alloc::boxed::Box;
use core::{
    fmt::Write,
    ptr::{read_volatile, write_volatile},
    sync::atomic::{AtomicUsize, Ordering},
};

const DATA: usize = 0x00;
const STATE: usize = 0x04;
const CTRL: usize = 0x08;
const INTCLEAR: usize = 0x0C;
const BAUDDIV: usize = 0x10;

const STATE_TX_FULL: u32 = 1 << 0;
const STATE_RX_FULL: u32 = 1 << 1;
const CTRL_TX_EN: u32 = 1 << 0;
const CTRL_RX_EN: u32 = 1 << 1;
const CTRL_RX_INT_EN: u32 = 1 << 3;
const INT_RX: u32 = 1 << 1;

static DEVADDR: AtomicUsize = AtomicUsize::new(0);

struct CmsdkUart {
    base: usize,
}

impl CmsdkUart {
    const fn new(base: usize) -> Self {
        Self { base }
    }

    fn init(&self, clock: u32, baud: u32) {
        unsafe {
            write_volatile((self.base + CTRL) as *mut u32, 0);
            // BAUDDIV must be at least 16.
            write_volatile((self.base + BAUDDIV) as *mut u32, (clock / baud).max(16));
            write_volatile((self.base + CTRL) as *mut u32, CTRL_TX_EN | CTRL_RX_EN);
        }
    }

    fn put(&self, c: u8) {
        unsafe {
            while read_volatile((self.base + STATE) as *const u32) & STATE_TX_FULL != 0 {
                core::hint::spin_loop();
            }
            write_volatile((self.base + DATA) as *mut u32, c as u32);
        }
    }

    fn set_rx_interrupt(&self, enable: bool) {
        unsafe {
            let ctrl = read_volatile((self.base + CTRL) as *const u32);
            let ctrl = if enable {
                ctrl | CTRL_RX_INT_EN
            } else {
                ctrl & !CTRL_RX_INT_EN
            };
            write_volatile((self.base + CTRL) as *mut u32, ctrl);
        }
    }

    /// Clear the RX interrupt. It is set when a byte is received, and stays
    /// set until cleared, regardless of the received data.
    fn clear_rx_interrupt(&self) {
        unsafe { write_volatile((self.base + INTCLEAR) as *mut u32, INT_RX) };
    }

    fn get(&self) -> Option<u8> {
        unsafe {
            if read_volatile((self.base + STATE) as *const u32) & STATE_RX_FULL != 0 {
                Some(read_volatile((self.base + DATA) as *const u32) as u8)
            } else {
                None
            }
        }
    }

    fn write_bytes(&self, s: &str) {
        for c in s.bytes() {
            self.put(c);
        }
    }
}

unsafe fn unsafe_puts(data: &str) {
    CmsdkUart::new(DEVADDR.load(Ordering::Relaxed)).write_bytes(data);
}

/// Write to the console without any lock, for fatal errors.
pub struct UnsafeConsole;

impl Write for UnsafeConsole {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        unsafe { unsafe_puts(s) };
        Ok(())
    }
}

/// Initialize the UART and register `unsafe_puts()` for early messages.
pub fn init_port(base: usize, clock: u32) {
    CmsdkUart::new(base).init(clock, 115200);
    DEVADDR.store(base, Ordering::Relaxed);
    awkernel_lib::console::register_unsafe_puts(unsafe_puts);
}

/// Register the console. The logger is available after this.
///
/// `rx_irq` is the RX interrupt of the UART.
pub fn init(base: usize, rx_irq: u16) {
    awkernel_lib::console::register_console(Box::new(Console {
        port: CmsdkUart::new(base),
        rx_irq,
    }));
}

pub struct Console {
    port: CmsdkUart,
    rx_irq: u16,
}

impl Write for Console {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.port.write_bytes(s);
        Ok(())
    }
}

impl awkernel_lib::console::Console for Console {
    fn enable(&mut self) {}

    fn disable(&mut self) {}

    fn enable_recv_interrupt(&mut self) {
        self.port.clear_rx_interrupt();
        self.port.set_rx_interrupt(true);
    }

    fn disable_recv_interrupt(&mut self) {
        self.port.set_rx_interrupt(false);
    }

    fn acknowledge_recv_interrupt(&mut self) {
        self.port.clear_rx_interrupt();
    }

    fn has_recv_interrupt(&self) -> bool {
        true
    }

    fn get(&mut self) -> Option<u8> {
        self.port.get()
    }

    fn put(&mut self, data: u8) {
        self.port.put(data);
    }

    fn irq_id(&self) -> u16 {
        self.rx_irq
    }
}
