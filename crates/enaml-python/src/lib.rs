// --------------------------------------------------------------------------------------
// Copyright (c) 2013-2026, Nucleic Development Team.
//
// Distributed under the terms of the Modified BSD License.
//
// The full license is in the file LICENSE, distributed with this software.
// --------------------------------------------------------------------------------------
use pyo3::prelude::*;
use pyo3::types::PyMapping;

mod alias;
mod callableref;
mod colorext;
mod declarative_function;
mod dynamicscope;
mod fontext;
mod funchelper;
mod signaling;
mod subscription_observer;
mod weakmethod;
mod winutil;

use alias::Alias;
use callableref::CallableRef as PublicCallableRef;
use colorext::Color;
use declarative_function::{BoundDeclarativeMethod, DeclarativeFunction};
use dynamicscope::{DynamicScope, Nonlocals, UserKeyError};
use fontext::Font;
use funchelper::call_func;
use signaling::{BoundSignal, Signal};
use subscription_observer::{SubscriptionCallableRef, SubscriptionObserver};
use weakmethod::WeakMethod;
use winutil::WinEnum;

/// Lower a complete source expression through the Rust Rowan parser.
#[pyfunction]
fn lower_expression_ast(py: Python<'_>, source: &str) -> PyResult<Py<PyAny>> {
    enaml_ast::lower_expression_ast(py, source)
}

#[pyfunction]
fn lower_assignment_ast(py: Python<'_>, source: &str) -> PyResult<Py<PyAny>> {
    enaml_ast::lower_assignment_ast(py, source)
}

#[pyfunction]
fn lower_simple_statement_ast(py: Python<'_>, source: &str) -> PyResult<Py<PyAny>> {
    enaml_ast::lower_simple_statement_ast(py, source)
}

#[pyfunction]
fn lower_compound_statement_ast(py: Python<'_>, source: &str) -> PyResult<Py<PyAny>> {
    enaml_ast::lower_compound_statement_ast(py, source)
}

#[pyfunction]
fn lower_enaml_ast(py: Python<'_>, source: &str) -> PyResult<Py<PyAny>> {
    enaml_ast::lower_enaml_ast(py, source)
}

#[pyfunction]
fn lower_python_module_ast(py: Python<'_>, source: &str) -> PyResult<Py<PyAny>> {
    enaml_ast::lower_python_module_ast(py, source)
}

#[pyfunction]
fn lower_module_ast(py: Python<'_>, source: &str) -> PyResult<Py<PyAny>> {
    enaml_ast::lower_module_ast(py, source)
}

/// Python module entry point for enaml Rust extensions
#[pymodule]
fn _rust(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(lower_expression_ast, m)?)?;
    m.add_function(wrap_pyfunction!(lower_assignment_ast, m)?)?;
    m.add_function(wrap_pyfunction!(lower_simple_statement_ast, m)?)?;
    m.add_function(wrap_pyfunction!(lower_compound_statement_ast, m)?)?;
    m.add_function(wrap_pyfunction!(lower_enaml_ast, m)?)?;
    m.add_function(wrap_pyfunction!(lower_python_module_ast, m)?)?;
    m.add_function(wrap_pyfunction!(lower_module_ast, m)?)?;
    // Color class
    m.add_class::<Color>()?;

    // Font class and enums
    m.add_class::<Font>()?;
    m.add_class::<fontext::FontStyle>()?;
    m.add_class::<fontext::FontStretch>()?;
    m.add_class::<fontext::FontCaps>()?;

    // Alias descriptor class
    m.add_class::<Alias>()?;

    // SubscriptionObserver classes
    m.add_class::<SubscriptionCallableRef>()?;
    m.add_class::<SubscriptionObserver>()?;

    // Public weak callable types
    m.add_class::<WeakMethod>()?;
    m.add_class::<PublicCallableRef>()?;

    // Public weak signal types
    m.add_class::<Signal>()?;
    m.add_class::<BoundSignal>()?;

    // DeclarativeFunction classes
    m.add_class::<DeclarativeFunction>()?;
    m.add_class::<BoundDeclarativeMethod>()?;

    // DynamicScope class
    m.add_class::<DynamicScope>()?;
    PyMapping::register::<DynamicScope>(m.py())?;
    m.add_class::<Nonlocals>()?;
    m.add("UserKeyError", m.py().get_type::<UserKeyError>())?;

    // funchelper function for call with dynamic scope
    m.add_function(wrap_pyfunction!(call_func, m)?)?;

    // WinUtil classes and functions
    m.add_class::<WinEnum>()?;
    m.add_function(wrap_pyfunction!(winutil::load_icon, m)?)?;
    m.add_function(wrap_pyfunction!(winutil::create_oic_sample, m)?)?;
    m.add_function(wrap_pyfunction!(winutil::create_oic_hand, m)?)?;
    m.add_function(wrap_pyfunction!(winutil::create_oic_ques, m)?)?;
    m.add_function(wrap_pyfunction!(winutil::create_oic_bang, m)?)?;
    m.add_function(wrap_pyfunction!(winutil::create_oic_note, m)?)?;
    m.add_function(wrap_pyfunction!(winutil::create_oic_winlogo, m)?)?;
    m.add_function(wrap_pyfunction!(winutil::create_oic_warning, m)?)?;
    m.add_function(wrap_pyfunction!(winutil::create_oic_error, m)?)?;
    m.add_function(wrap_pyfunction!(winutil::create_oic_information, m)?)?;
    m.add_function(wrap_pyfunction!(winutil::create_oic_shield, m)?)?;

    m.add("__name__", "enaml._rust")?;
    Ok(())
}
