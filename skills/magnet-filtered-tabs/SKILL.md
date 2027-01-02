---
name: magnet-filtered-tabs
description: Create and display a filtered browser tab in Magnet from a natural language request using Magnet MCP.
---

# Open a filtered Magnet tab

1. Call `get_library_status` and check that tab creation is allowed.
2. Call `list_tags` to resolve names and hierarchy to IDs. Ask the user to resolve ambiguous tag names.
3. Translate the request into a filter: optional absolute `directory`, optional `query`, `included_tag_ids`, `excluded_tag_ids`, and `include_subfolders`. Included tags are combined with AND. Do not invent IDs.
4. Use `search_files` with that filter to inspect the result count and a small sample. Explain any limitations of the requested filter.
5. Call `create_filtered_tab` when the user asks to open the tab. Report the returned tab ID and filter. Use `list_browser_tabs` to inspect existing tabs if needed.
