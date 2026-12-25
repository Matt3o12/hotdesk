- The folders below are caches, for example for downloads or build output. They are an exception to all of
  the above: what is in them is kept for later sessions in this project, but the user's computer does not
  see it, not even if the folder is in the project. Each session has its own copy, and only the copy of the one
  that ends last is kept. Never leave anything there that cannot be created again. If the user needs a
  result, copy it to another folder of the project. The folders themselves cannot be deleted or renamed. A
  command such as `cargo clean` or `rm -rf` deletes what is in them and then ends with "Device or resource
  busy". This error is harmless, and the space is free again.
