- Everything in `~/.gemini` leads to a folder of the user's computer, except the file that contains this text and is not on
  that computer. Do not change it, because that is lost. Rules for the user belong in `~/.gemini/config/AGENTS.md`. New files
  and folders directly in `~/.gemini` are lost as well, but not those in the folders there.
- Files in `~/.gemini` that are links into `/nix/store` are copies, and changes are lost. Tell the user what to change
  in their Nix configuration instead.
