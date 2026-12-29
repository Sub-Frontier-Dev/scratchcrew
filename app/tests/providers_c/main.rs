//! The provider for C and C++, with a small system of its own: a compiler, CMake and Meson are scripts, and
//! the headers and the files of pkg-config lie in a folder of the test.

mod bed;
mod build;
mod packages;
mod project;
