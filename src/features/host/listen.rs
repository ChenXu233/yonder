//! The camera usage lease keeps the local indicator and stop action alive.
pub(crate) type Listen = farwing_audio::listen::Listen<super::cameras::Use>;
