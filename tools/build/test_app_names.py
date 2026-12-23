import gzip
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

import app_names


class StoreMetadataTests(unittest.TestCase):
    def test_android_names_escape_xml_characters(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            with patch.object(app_names, 'app_names', return_value={'en': 'Capy & <Canvas>'}):
                app_names.write_names('android', output)
            resource = ET.parse(output / 'values/app_name.xml')
            self.assertEqual(resource.findtext('string'), 'Capy & <Canvas>')

    def test_tracked_linux_metadata_matches_fluent_and_regenerates_identically(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            paths = ['art.capycanvas.CapyCanvas.desktop', 'art.capycanvas.CapyCanvas.metainfo.xml']
            original = {name: (app_names.ROOT / 'apps/layer-linux-gpu' / name).read_bytes() for name in paths}
            for name, contents in original.items():
                (output / name).write_bytes(contents)
            for _ in range(2):
                app_names.write_names('linux', output)
                self.assertEqual({name: (output / name).read_bytes() for name in paths}, original)
            regional = {'zh-Hans': ['zh_CN', 'zh-CN', 'zh'], 'zh-Hant': ['zh_TW', 'zh-TW', 'zh_HK', 'zh-HK', 'zh_MO', 'zh-MO'], 'pt-BR': ['pt_BR', 'pt-BR', 'pt']}
            folders = {language: folder for folder, languages in regional.items() for language in languages}
            languages = sorted(['ja', 'ko', 'es', 'id', 'fr', 'de', 'ru', 'th', 'vi', 'tr', 'it', *folders])
            desktop = (output / paths[0]).read_text(encoding='utf-8')
            for field in ['Name', 'Comment', 'Keywords']:
                labels = dict(re.findall(rf'^{field}\[([^]]+)\]=(.*)$', desktop, re.M))
                self.assertEqual(sorted(labels), [language for language in languages if '-' not in language])
                for language, folder in folders.items():
                    if '-' not in language:
                        self.assertEqual(labels[language], labels[regional[folder][0]])
            component = ET.parse(output / paths[1]).getroot()
            description = component.find('description')
            features = len(app_names.store_keys('feature'))
            groups = [(component, 'name', 1), (component, 'summary', 1), (description, 'p', 2), (description.find('ul'), 'li', features), (component.find('keywords'), 'keyword', 3)]
            groups += [(screenshot, 'caption', 1) for screenshot in component.findall('screenshots/screenshot')]
            for parent, tag, count in groups:
                elements = parent.findall(tag)
                self.assertEqual(sum(app_names.XML_LANG not in element.attrib for element in elements), count)
                self.assertEqual(sorted(element.get(app_names.XML_LANG) for element in elements if app_names.XML_LANG in element.attrib), sorted(languages * count))
                translations = {}
                for element in elements:
                    translations.setdefault(element.get(app_names.XML_LANG), []).append(element.text)
                for language, folder in folders.items():
                    self.assertEqual(translations[language], translations[regional[folder][0]])
                self.assertEqual([element.get(app_names.XML_LANG) for element in elements][-2:], ['zh', 'pt'])
            self.assertEqual(len(component.findall('screenshots/screenshot')), len(app_names.store_keys('caption')))
            for screenshot in component.findall('screenshots/screenshot'):
                self.assertEqual([element.get(app_names.XML_LANG) for element in screenshot.findall('image')][-2:], ['zh', 'pt'])
                images = {element.get(app_names.XML_LANG): element for element in screenshot.findall('image')}
                english = images.pop(None)
                self.assertRegex(english.text, r'^https://capycanvas\.art/store/flatpak/en/\d\d-[a-z]+\.png$')
                self.assertEqual(sorted(images), languages)
                for language, image in images.items():
                    self.assertEqual(image.text, english.text.replace('/en/', f'/{folders.get(language, language)}/'))
                    self.assertEqual({k: v for k, v in image.attrib.items() if k != app_names.XML_LANG}, english.attrib)

    def test_language_enrichment_preserves_catalog_and_replaces_stale_languages(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'catalog.xml.gz'
            source = b'''<components origin="capycanvas" version="1.0">
              <component type="desktop-application"><id>art.capycanvas.CapyCanvas</id>
                <summary xml:lang="ja">\xe7\xb5\xb5\xe3\x82\x92\xe6\x8f\x8f\xe3\x81\x8f</summary>
                <supports><internet>offline-only</internet><control>tablet</control></supports>
                <requires><display_length>280</display_length></requires>
                <languages><lang percentage="20">obsolete</lang></languages>
              </component>
              <component><id>another.app</id><languages><lang>fr</lang></languages></component>
            </components>'''
            path.write_bytes(gzip.compress(source))
            app_names.write_catalog_languages(path)
            first = path.read_bytes()
            catalog = ET.fromstring(gzip.decompress(first))
            component = catalog.find("component[id='art.capycanvas.CapyCanvas']")
            self.assertEqual(catalog.attrib, {'origin': 'capycanvas', 'version': '1.0'})
            self.assertEqual(component.findtext('summary'), '絵を描く')
            self.assertEqual(component.findtext('supports/internet'), 'offline-only')
            self.assertEqual(component.findtext('supports/control'), 'tablet')
            self.assertEqual(component.findtext('requires/display_length'), '280')
            languages = {element.text: element.attrib for element in component.findall('languages/lang')}
            self.assertEqual(len(languages), 15)
            for locale in ['en', 'ja', 'zh_CN', 'zh_TW', 'pt_BR', 'th']:
                self.assertEqual(languages[locale], {'percentage': '100'})
            self.assertNotIn('obsolete', languages)
            self.assertEqual(catalog.findtext("component[id='another.app']/languages/lang"), 'fr')
            app_names.write_catalog_languages(path)
            self.assertEqual(path.read_bytes(), first)

    def test_catalog_without_the_application_is_left_untouched(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'catalog.xml.gz'
            original = gzip.compress(b'<components><component><id>another.app</id></component></components>')
            path.write_bytes(original)
            with self.assertRaisesRegex(ValueError, 'must contain art.capycanvas.CapyCanvas'):
                app_names.write_catalog_languages(path)
            self.assertEqual(path.read_bytes(), original)


if __name__ == '__main__':
    unittest.main()
