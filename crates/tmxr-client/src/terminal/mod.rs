//! The attached client's terminal: modes in, modes out, input pump.

mod guard;
mod input;
mod keys;
mod probe;
mod process;

pub use guard::Guard;
pub use input::{
    Input,
    Sender,
    forward,
    spawn_input,
};
pub use keys::{
    Keys,
    reads_vt,
    window_size,
};
pub use probe::PROBE_WAIT;
pub use process::{
    end_server,
    exec,
    hang_up_parent,
    run_lock,
    suspend,
    tty_name,
    wait_for_exit,
};
