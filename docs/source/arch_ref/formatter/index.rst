.. _arch_formatter:

=========
Formatter
=========

The standalone Enaml formatter shares the Rowan parser, typed CST, source map,
and syntax infrastructure with the language server.  It provides a library API
and a command-line executable, without depending on the LSP protocol or PyO3
AST conversion.

.. toctree::
   :maxdepth: 2

   architecture
