# Pinned rustc.bzl construct_arguments sets CARGO_MANIFEST_DIR from
# the configured owner's main-repository package for a genuine Source root.
# Compare the exact retained string, with the existing File coordinate.
def _manifest_dir(provider, value):
    owner = getattr(provider, "owner", None)
    root = getattr(provider, "root", None)
    if type(owner) != "Label" or owner.repo_name != "" or not _relative(owner.package, empty = True):
        return False
    if (type(root) != "File" or root.owner == None or not root.is_source
            or root.is_directory or root.is_symlink or root.root.path != ""
            or root.owner.repo_name != "" or root.owner.package != owner.package
            or not _relative(root.path)):
        return False
    if owner.package and not root.path.startswith(owner.package + "/"):
        return False
    expected = "${pwd}" + ("/" + owner.package if owner.package else "")
    return type(value) == "string" and value == expected


