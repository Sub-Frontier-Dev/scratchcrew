<!-- The sentences of the catalog of the code index: what `scratchcrew index` prints and what the tool
code_index answers. Each part starts with a comment line that names it, and takes the values in braces.
User: app/crates/index/src/index/catalog.rs. -->
<!-- part catalog-new-library-projects-since-the -->
New library projects since the last index: {FRESH}. Look up their API there before you use them.
<!-- part catalog-not-indexed -->
Not indexed: {ENTRY} {VERSION} ({YET})
<!-- part catalog-not-indexed-more-libraries -->
Not indexed: {MISSING} more libraries
<!-- part catalog-other-build -->
The build files or the patches changed since the last build, so these libraries can have another version or other code than the project needs: {LIBRARIES}. Only a build tells what the project uses. If you can run commands, run scratchcrew index --build in the repository, and then do what its answer says.
<!-- part catalog-version-only -->
{ENTRY} {VERSION}
<!-- part catalog-version-and-named -->
{ENTRY} {VERSION} (the project names {NAMED})
<!-- part catalog-and-more -->
, and {MORE} more
<!-- part catalog-look-up-every-name-from -->
Look up every name from a library in these projects before you use it. Do not write it from memory.
<!-- part catalog-projects-of-related-libraries-other -->
Projects of related libraries (other modules of your libraries, and the libraries that they use): {SHOWN}{MORE}
<!-- part catalog-more-related-libraries-are-being -->
More related libraries are being indexed in the background.
<!-- part catalog-if-you-do-not-know -->
If you do not know the project of a name, call code_lookup with the name. It searches all of these projects at once.
<!-- part catalog-libraries-that-other-libraries-use -->
{OTHER} libraries that other libraries use are not indexed yet.
<!-- part catalog-not-searched -->
{COUNT} libraries of the build are not in the index yet, so this answer does not cover them. If you have the tool code_index, it adds a library by its name.
<!-- part catalog-the-platforms-of-this-build -->
The platforms of this build manage {MANAGED} libraries. To find the name of a library that the build needs, run: scratchcrew artifacts WORD
<!-- part catalog-if-you-have-the-code -->
If you have the code_index tool of the web server, use it to index one more library or to build again. Give it the folder above and the library name. It also gets a library that the build does not use from its package registry.
