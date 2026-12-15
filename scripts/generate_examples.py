#!/usr/bin/env python3
"""Create deterministic, original CC0 reading fixtures with Python's standard library.

SPDX-License-Identifier: CC0-1.0
The generated text, graphics and PDF files are dedicated to the public domain.
"""
from pathlib import Path
import zlib

ROOT = Path(__file__).resolve().parent.parent
EXAMPLES = ROOT / 'examples'


def pdf_string(text):
    return '(' + text.replace('\\', '\\\\').replace('(', '\\(').replace(')', '\\)') + ')'


def write_pdf(path, pages, image_only=False, *, station_headings=False):
    objects = []

    def add(data=b''):
        objects.append(data.encode() if isinstance(data, str) else data)
        return len(objects)

    def stream(data, extra=''):
        packed = zlib.compress(data)
        return add(f'<< /Length {len(packed)} /Filter /FlateDecode {extra} >>\nstream\n'.encode() + packed + b'\nendstream')

    catalog, page_tree = add(), add()
    font = add('<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>')
    image = None
    if image_only:
        # Original geometric color chart: no photographed or sourced material.
        width, height = 192, 128
        pixels = bytes(value for y in range(height) for x in range(width)
                       for value in (40 + x * 200 // width, 40 + y * 180 // height, 70 + ((x // 24 + y // 16) % 2) * 130))
        image = stream(pixels, f'/Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceRGB /BitsPerComponent 8')
    page_ids = []
    for number in range(pages):
        page_id = add()
        page_ids.append(page_id)
        if image_only:
            commands = b'q 480 0 0 320 60 180 cm /Chart Do Q'
            resources = f'<< /XObject << /Chart {image} 0 R >> >>'
        else:
            lines = [
                'Omapdf Reading Lab',
                f'Page {number + 1} of {pages}',
                'Original test material. CC0 public-domain dedication.',
                '',
                'A quiet desk leaves room for a page, a pencil, and a question.',
                'Read one line, pause, and follow the next idea at your own pace.',
                'Bookmarks keep a place. Highlights keep a thought worth revisiting.',
                'A preview lets two distant passages share the same small screen.',
                '',
                f'This is reading station {number + 1:04d}. Its marker is station{number + 1:04d}.',
                'The word permittivity is a search target in this generated document.',
                'Search, select, copy, and annotate these original sentences freely.',
            ]
            lines += [f'Exercise {line + 1:02d}: compare a sentence, keep a note, then continue reading.' for line in range(18)]
            commands = ('BT /F1 12 Tf 48 744 Td 18 TL\n' + '\n'.join(pdf_string(line) + ' Tj T*' for line in lines) + '\nET').encode()
            # A simple original diagram also exercises vector rendering.
            commands += b'\nq 0.15 0.45 0.65 rg 48 95 150 24 re f 0.55 0.7 0.3 rg 220 95 100 24 re f Q'
            resources = f'<< /Font << /F1 {font} 0 R >> >>'
        content = stream(commands)
        objects[page_id - 1] = f'<< /Type /Page /Parent {page_tree} 0 R /MediaBox [0 0 612 792] /Resources {resources} /Contents {content} 0 R >>'.encode()
    outlines = add()
    if station_headings:
        # The menu scroll test needs more rows than the expanded panel can fit.
        entries = [add() for _ in page_ids]
        for i, entry in enumerate(entries):
            prev = f' /Prev {entries[i - 1]} 0 R' if i else ''
            next_entry = f' /Next {entries[i + 1]} 0 R' if i + 1 < pages else ''
            objects[entry - 1] = f'<< /Title (Reading station {i + 1}) /Parent {outlines} 0 R{prev}{next_entry} /Dest [{page_ids[i]} 0 R /Fit] >>'.encode()
        objects[outlines - 1] = f'<< /Type /Outlines /First {entries[0]} 0 R /Last {entries[-1]} 0 R /Count {pages} >>'.encode()
    else:
        preface, chapter, section, subheading = add(), add(), add(), add()
        target = page_ids[min(29, pages - 1)]
        objects[preface - 1] = f'<< /Title (Preface) /Parent {outlines} 0 R /Next {chapter} 0 R /Dest [{page_ids[0]} 0 R /Fit] >>'.encode()
        objects[chapter - 1] = f'<< /Title (1. READING LAB) /Parent {outlines} 0 R /Prev {preface} 0 R /First {section} 0 R /Last {section} 0 R /Count 2 /Dest [{target} 0 R /Fit] >>'.encode()
        objects[section - 1] = f'<< /Title (1.1 History of a reading session) /Parent {chapter} 0 R /First {subheading} 0 R /Last {subheading} 0 R /Count 1 /Dest [{target} 0 R /Fit] >>'.encode()
        objects[subheading - 1] = f'<< /Title (Starting points) /Parent {section} 0 R /Dest [{target} 0 R /Fit] >>'.encode()
        objects[outlines - 1] = f'<< /Type /Outlines /First {preface} 0 R /Last {chapter} 0 R /Count 4 >>'.encode()
    objects[catalog - 1] = f'<< /Type /Catalog /Pages {page_tree} 0 R /Outlines {outlines} 0 R >>'.encode()
    objects[page_tree - 1] = f'<< /Type /Pages /Count {pages} /Kids [{" ".join(f"{page} 0 R" for page in page_ids)}] >>'.encode()
    info = add('<< /Title (Omapdf Reading Lab) /Author (Omapdf contributors) /Subject (Original CC0 test fixture) >>')
    output = bytearray(b'%PDF-1.4\n%\xe2\xe3\xcf\xd3\n')
    offsets = [0]
    for index, data in enumerate(objects, 1):
        offsets.append(len(output))
        output.extend(f'{index} 0 obj\n'.encode() + data + b'\nendobj\n')
    xref = len(output)
    output.extend(f'xref\n0 {len(offsets)}\n0000000000 65535 f \n'.encode())
    for offset in offsets[1:]:
        output.extend(f'{offset:010d} 00000 n \n'.encode())
    output.extend(f'trailer\n<< /Size {len(offsets)} /Root {catalog} 0 R /Info {info} 0 R >>\nstartxref\n{xref}\n%%EOF\n'.encode())
    path.write_bytes(output)


def main():
    EXAMPLES.mkdir(exist_ok=True)
    write_pdf(EXAMPLES / 'reading-lab.pdf', 32)
    write_pdf(EXAMPLES / 'large-reading-lab.pdf', 1220)
    write_pdf(EXAMPLES / 'color-chart.pdf', 4, image_only=True)
    for name in ['reading-lab.pdf', 'large-reading-lab.pdf', 'color-chart.pdf']:
        print(f'{name}: {(EXAMPLES / name).stat().st_size:,} bytes')


if __name__ == '__main__':
    main()
