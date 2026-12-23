//! Puerto serie compatible con el 16550, por sondeo: lo justo para que un núcleo escriba y lea
//! una terminal. Las interrupciones llegarán con el PLIC, que es quien las reparte.

use std::collections::VecDeque;

pub const UART_BASE: u64 = 0x1000_0000;
pub const UART_SIZE: u64 = 0x100;

const DATA: u64 = 0;
const INTERRUPT_ENABLE: u64 = 1;
const INTERRUPT_IDENTITY: u64 = 2;
const LINE_CONTROL: u64 = 3;
const MODEM_CONTROL: u64 = 4;
const LINE_STATUS: u64 = 5;
const SCRATCH: u64 = 7;

const LINE_CONTROL_DIVISOR_LATCH: u8 = 1 << 7;
const LINE_STATUS_DATA_READY: u8 = 1 << 0;
/// El transmisor siempre está libre: la salida se guarda al momento.
const LINE_STATUS_TRANSMITTER_EMPTY: u8 = (1 << 5) | (1 << 6);
const NO_INTERRUPT_PENDING: u8 = 1;

#[derive(Clone, Debug, Default)]
pub struct Uart {
    input: VecDeque<u8>,
    output: Vec<u8>,
    interrupt_enable: u8,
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
            INTERRUPT_IDENTITY => NO_INTERRUPT_PENDING,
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
            DATA => self.output.push(value),
            INTERRUPT_ENABLE if self.divisor_latch() => self.divisor[1] = value,
            INTERRUPT_ENABLE => self.interrupt_enable = value & 0x0f,
            LINE_CONTROL => self.line_control = value,
            MODEM_CONTROL => self.modem_control = value,
            SCRATCH => self.scratch = value,
            // El control de FIFO no cambia nada aquí: la cola de entrada no tiene límite.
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
}
