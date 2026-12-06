"""paper-docx 0.2.1: one operation, the way its guide recommends: open, edit
through the guarded Paper API, save with docx.package.patch_save (keeps the
bytes of unchanged parts). Prints one JSON line.

usage: docx_paper_op.py OP IN OUT PARAMS_JSON

OP and PARAMS
  replace_one      {needle, new}           find_one(...).replace(new)
  replace_all      {needle, new}           docx.search.replace_all
  tracked_replace  {needle, new, author}   find_one(...).replace(new, tracked=True, author=)
  insert_after     {anchor, text}          docx.blocks.insert_blocks_after(anchor, [RichParagraph])
  add_comment      {needle, text, author, initials}   find_one(...).comment(...)
  accept_author    {author}                document.revisions.accept_all(author=)
  fill_cell        {table, row, col, text} docx.tableops.update_cell(document.tables[table], row, col)
                                           (all 0-based; col is the layout-grid column)
  open_save        {}                      open and patch_save with no edit

A PaperRefusal (the library's documented "cannot guarantee this") is reported as
{"refused": true, "error_type", "message"}; any other exception as {"error": ...}.
"""
import json
import sys
import time

t0 = time.perf_counter()
op, src, out, params = sys.argv[1], sys.argv[2], sys.argv[3], json.loads(sys.argv[4])
res = {"op": op, "ok": False}
try:
    import docx
    from docx.errors import PaperRefusal
    from docx.package import patch_save

    t_import = time.perf_counter()
    try:
        document = docx.Document(src)
        t_open = time.perf_counter()
        if op == "replace_one":
            from docx.search import find_one

            r = find_one(document, params["needle"]).replace(params["new"])
            res["detail"] = r.to_dict()
        elif op == "replace_all":
            from docx.search import replace_all

            r = replace_all(document, params["needle"], params["new"])
            res["detail"] = {"replaced_count": r.replaced_count, "refused": len(r.refused),
                             "refused_first": [dict(x) for x in r.refused[:3]]}
        elif op == "tracked_replace":
            from docx.search import find_one

            r = find_one(document, params["needle"]).replace(params["new"], tracked=True, author=params["author"])
            res["detail"] = r.to_dict()
        elif op == "insert_after":
            from docx.blocks import RichParagraph, TextRun, insert_blocks_after

            r = insert_blocks_after(document, params["anchor"], blocks=[RichParagraph([TextRun(params["text"])])])
            res["detail"] = r.to_dict() if hasattr(r, "to_dict") else str(r)
        elif op == "add_comment":
            from docx.search import find_one

            c = find_one(document, params["needle"]).comment(params["text"], author=params["author"],
                                                             initials=params.get("initials"))
            res["detail"] = {"comment_id": getattr(c, "comment_id", None)}
        elif op == "accept_author":
            n = document.revisions.accept_all(author=params["author"])
            res["detail"] = {"accepted": n}
        elif op == "fill_cell":
            from docx.tableops import update_cell

            r = update_cell(document.tables[params["table"]], params["row"], params["col"], params["text"])
            res["detail"] = r.to_dict()
        elif op == "open_save":
            pass
        else:
            raise SystemExit(f"unknown op {op}")
        t_edit = time.perf_counter()
        s = patch_save(src, document, out)
        res["save"] = {k: sorted(getattr(s, k)) if not isinstance(getattr(s, k), bool) else getattr(s, k)
                       for k in ("restored_parts", "changed_parts", "added_parts", "removed_parts", "verbatim_copy")
                       if hasattr(s, k)}
        res["ok"] = True
        res["phases_s"] = {"import": round(t_import - t0, 3), "open": round(t_open - t_import, 3),
                           "edit": round(t_edit - t_open, 3), "save": round(time.perf_counter() - t_edit, 3)}
    except PaperRefusal as exc:
        res["refused"] = True
        res["error_type"] = type(exc).__name__
        res["message"] = str(exc)[:600]
except Exception as exc:  # noqa: BLE001
    res["error"] = f"{type(exc).__name__}: {str(exc)[:600]}"
res["seconds"] = round(time.perf_counter() - t0, 3)
print(json.dumps(res, default=str))
