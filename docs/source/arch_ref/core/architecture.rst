.. _core_architecture:

Native core architecture
========================

``crates/enaml-python`` is the single PyO3 native extension crate.  It
implements the runtime objects formerly provided by individual C++ extension
modules and registers them under ``enaml._rust``.

Ownership boundaries
--------------------

The crate is divided by runtime responsibility:

* ``alias.rs`` implements aliases and declaration-related helpers;
* ``callableref.rs`` and ``funchelper.rs`` implement callable and function
  dispatch support;
* ``dynamicscope.rs`` owns dynamic scope and variable lookup;
* ``subscription_observer.rs`` owns subscription and dependency observation;
* ``signaling.rs`` owns signal and slot behavior;
* ``colorext.rs`` and ``fontext.rs`` implement native color and font values;
* ``weakmethod.rs`` implements weak bound-method references;
* ``declarative_function.rs`` implements declarative function storage;
* ``winutil.rs`` implements Windows-specific runtime support.

Python integration
------------------

Python modules remain the public API and import native types lazily or through
thin compatibility modules.  Native types must preserve existing constructor,
attribute, reference-count, and exception behavior.  Parser and tooling crates
may depend on ``enaml._rust`` only through their public Python or PyO3 APIs.
