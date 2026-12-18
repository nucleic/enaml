.. _arch_ref:

======================
Architecture Reference
======================

Native core architecture
========================

The native Python extension is built as a PyO3 workspace crate in
``crates/enaml-python``.  The crate owns bindings for Enaml runtime services
and exposes the ``enaml._rust`` extension module to the Python package.

.. toctree::
   :maxdepth: 2

   core/index
   parser/index
   formatter/index
   lsp/index
