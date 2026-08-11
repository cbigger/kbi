# KBI Registry Server

The registry server manages the lifecycle of MCP server packages on the KBI platform. It handles package validation, installation, uninstallation, and catalog queries.

## Tools

### install
Install an MCP server package from a local path.

**Arguments:**
- `source` (string, required): Path to the package directory.

**What it does:**
1. Validates the package structure and manifest.
2. Copies the package to the local registry storage.
3. Generates a SKILL.md stub if the package does not include one.
4. Returns the manifest YAML and installed path.

After installation, use `policy/create_profile` to generate the server's security profile.

### uninstall
Remove an installed MCP server package from the registry.

**Arguments:**
- `server_name` (string, required): Name of the server to uninstall.

### search
Search installed packages by name or description.

**Arguments:**
- `query` (string, required): Search text to match against package names and descriptions.

### get_manifest
Return the full kbi-manifest.yaml contents for an installed server.

**Arguments:**
- `server_name` (string, required): Name of the server.

### list_installed
List all installed MCP server packages with name, version, minimum ring, and description.

**Arguments:** None.

### update
Update an installed server package with a new version from a local path.

**Arguments:**
- `server_name` (string, required): Name of the server to update.
- `source` (string, required): Path to the new package directory.

The source package name must match the existing server name.

### validate_package
Validate a package without installing it. Checks manifest schema, required fields, runtime entry file, and SKILL.md presence.

**Arguments:**
- `source` (string, required): Path to the package directory to validate.

## Resources

- **Package Catalog** (`registry://catalog`): JSON list of all installed packages.
- **Installed Servers** (`registry://installed`): Summary of installed servers.
