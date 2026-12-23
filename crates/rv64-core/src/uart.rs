//! Puerto serie compatible con el 16550: la terminal de la máquina, por sondeo o con
//! interrupciones.

use std::collections::VecDeque;

pub const UART_BASE: u64 = 0x1000_0000;
pub const UART_SIZE: u64 = 0x100;
/// Número de fuente del puerto serie en el PLIC.
pub const UART_SOURCE: usize = 10;

const DATA: u64 = 0;
const INTERRUPT_ENABLE: u64 = 1;
/// Al leer, qué interrupción hay; al escribir, el control de las FIFO.
const INTERRUPT_IDENTITY: u64 = 2;
const LINE_CONTROL: u64 = 3;
const MODEM_CONTROL: u64 = 4;
const LINE_STATUS: u64 = 5;
const SCRATCH: u64 = 7;

const LINE_CONTROL_DIVISOR_LATCH: u8 = 1 << 7;
const LINE_STATUS_DATA_READY: u8 = 1 << 0;
/// El transmisor siempre está libre: la salida se guarda al momento.
const LINE_STATUS_TRANSMITTER_EMPTY: u8 = (1 << 5) | (1 << 6);

const ENABLE_RECEIVED: u8 = 1 << 0;
const ENABLE_TRANSMITTER_EMPTY: u8 = 1 << 1;
const IDENTITY_NONE: u8 = 1;
const IDENTITY_TRANSMITTER_EMPTY: u8 = 2;
const IDENTITY_RECEIVED: u8 = 4;
const IDENTITY_FIFOS_ENABLED: u8 = 0xc0;

#[derive(Clone, Debug, Default)]
pub struct Uart {
    input: VecDeque<u8>,
    output: Vec<u8>,
    interrupt_enable: u8,
    /// Hay que avisar de que el transmisor está libre; se apaga al leer la identidad.
    transmitter_notice: bool,
    fifos_enabled: bool,
    line_control: u8,
    modem_control: u8,
    scratch: u8,
    divisor: [u8; 2],
}

impl Uart {
    /// Encola bytes como si se hubieran tecleado.
    pub fn push_input(&mut self, bytes: &[u8]) {
        self.input.extend(bytes);
    }

    /// Se lleva lo escrito desde la última llamada.
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    /// Si el puerto está pidiendo atención.
    pub fn interrupting(&self) -> bool {
        self.identity() != IDENTITY_NONE
    }

    /// La interrupción más prioritaria que está habilitada y pendiente.
    fn identity(&self) -> u8 {
        if self.interrupt_enable & ENABLE_RECEIVED != 0 && !self.input.is_empty() {
            IDENTITY_RECEIVED
        } else if self.interrupt_enable & ENABLE_TRANSMITTER_EMPTY != 0 && self.transmitter_notice {
            IDENTITY_TRANSMITTER_EMPTY
        } else {
            IDENTITY_NONE
        }
    }

    fn divisor_latch(&self) -> bool {
        self.line_control & LINE_CONTROL_DIVISOR_LATCH != 0
    }

    /// Leer el registro de datos saca un byte de la cola, así que leer también muta.
    pub fn read(&mut self, offset: u64) -> u8 {
        match offset {
            DATA if self.divisor_latch() => self.divisor[0],
            DATA => self.input.pop_front().unwrap_or(0),
            INTERRUPT_ENABLE if self.divisor_latch() => self.divisor[1],
            INTERRUPT_ENABLE => self.interrupt_enable,
            INTERRUPT_IDENTITY => {
                let identity = self.identity();
                if identity == IDENTITY_TRANSMITTER_EMPTY {
                    self.transmitter_notice = false;
                }
                let fifos = if self.fifos_enabled {
                    IDENTITY_FIFOS_ENABLED
                } else {
                    0
                };
                identity | fifos
            }
            LINE_CONTROL => self.line_control,
            MODEM_CONTROL => self.modem_control,
            LINE_STATUS if self.input.is_empty() => LINE_STATUS_TRANSMITTER_EMPTY,
            LINE_STATUS => LINE_STATUS_TRANSMITTER_EMPTY | LINE_STATUS_DATA_READY,
            SCRATCH => self.scratch,
            _ => 0,
        }
    }

    pub fn write(&mut self, offset: u64, value: u8) {
        match offset {
            DATA if self.divisor_latch() => self.divisor[0] = value,
            DATA => {
                self.output.push(value);
                self.transmitter_notice = true;
            }
            INTERRUPT_ENABLE if self.divisor_latch() => self.divisor[1] = value,
            INTERRUPT_ENABLE => {
                let before = std::mem::replace(&mut self.interrupt_enable, value & 0x0f);
                // Habilitarla con el transmisor ya libre avisa en el momento.
                if !before & self.interrupt_enable & ENABLE_TRANSMITTER_EMPTY != 0 {
                    self.transmitter_notice = true;
                }
            }
            INTERRUPT_IDENTITY => self.fifos_enabled = value & 1 != 0,
            LINE_CONTROL => self.line_control = value,
            MODEM_CONTROL => self.modem_control = value,
            SCRATCH => self.scratch = value,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_read_in_order_and_reported_in_line_status() {
        let mut uart = Uart::default();
        assert_eq!(uart.read(LINE_STATUS) & LINE_STATUS_DATA_READY, 0);
        uart.push_input(b"ok");
        assert_eq!(uart.read(LINE_STATUS) & LINE_STATUS_DATA_READY, 1);
        assert_eq!([uart.read(DATA), uart.read(DATA)], *b"ok");
        assert_eq!(uart.read(LINE_STATUS) & LINE_STATUS_DATA_READY, 0);
    }

    #[test]
    fn setting_the_baud_rate_prints_nothing() {
        let mut uart = Uart::default();
        uart.write(LINE_CONTROL, LINE_CONTROL_DIVISOR_LATCH | 3);
        uart.write(DATA, 0x01);
        uart.write(LINE_CONTROL, 3);
        uart.write(DATA, b'A');
        assert_eq!(uart.take_output(), b"A");
        assert!(uart.take_output().is_empty());
    }

    #[test]
    fn typing_interrupts_only_when_enabled_and_until_it_is_read() {
        let mut uart = Uart::default();
        uart.push_input(b"a");
        assert!(!uart.interrupting());
        uart.write(INTERRUPT_ENABLE, ENABLE_RECEIVED);
        assert_eq!(uart.read(INTERRUPT_IDENTITY), IDENTITY_RECEIVED);
        uart.read(DATA);
        assert!(!uart.interrupting());
    }

    #[test]
    fn reading_the_identity_dismisses_the_transmitter_notice() {
        let mut uart = Uart::default();
        uart.write(INTERRUPT_ENABLE, ENABLE_TRANSMITTER_EMPTY);
        assert_eq!(uart.read(INTERRUPT_IDENTITY), IDENTITY_TRANSMITTER_EMPTY);
        assert!(!uart.interrupting());
        uart.write(DATA, b'x');
        assert!(uart.interrupting());
    }
}
