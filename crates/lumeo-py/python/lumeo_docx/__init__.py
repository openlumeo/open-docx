"""Lumeo Office for Word (lumeo-docx): let agents edit existing .docx files safely.

    import lumeo_docx
    doc = lumeo_docx.open("report.docx")   # or lumeo_docx.create("memo.docx")
    doc.outline(budget=2000)
    receipt = doc.commit(ops, expect=doc.revision)
    assert doc.verify()["passed"]
    doc.save()

Every failure raises :class:`Refusal` with ``kind``, ``where_``, ``why``,
``retryable`` and ``options``. ``FORMATS`` lists the formats this build edits.
"""

from ._native import FORMATS, Document, __version__, create, open
from ._refusal import Refusal

FORMATS = tuple(FORMATS)

__all__ = ["Document", "FORMATS", "Refusal", "create", "open", "__version__"]
