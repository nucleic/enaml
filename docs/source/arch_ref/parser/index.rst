.. _arch_parser:

========================================
Parser and AST conversion
========================================

The parser subsystem converts Enaml source into lossless Rust syntax, then,
for the Python API, converts that syntax into the existing Python and Enaml AST
object families.

.. toctree::
   :maxdepth: 2

   architecture
   ast_conversion
   adding_peg_rules
