"""验证两平台安装配置公开 Markdown 文件关联，桌面快捷方式由用户选择。"""

from pathlib import Path
import plistlib
import re
import unittest


ROOT = Path(__file__).resolve().parent.parent


class PackageDesktopTest(unittest.TestCase):
    def test_macos_imports_both_markdown_extensions_as_an_alternate_editor(self):
        plist = plistlib.loads((ROOT / "resources/macos/Info.plist").read_bytes())
        identifier = "net.daringfireball.markdown"
        declarations = {item["UTTypeIdentifier"]: item for item in plist.get("UTImportedTypeDeclarations", [])}
        self.assertIn(identifier, declarations)
        self.assertEqual(declarations[identifier]["UTTypeTagSpecification"]["public.filename-extension"], ["md", "markdown"])
        editor = next(item for item in plist["CFBundleDocumentTypes"] if identifier in item["LSItemContentTypes"])
        self.assertEqual(editor["CFBundleTypeRole"], "Editor")
        self.assertEqual(editor["LSHandlerRank"], "Alternate")

    def test_macos_also_matches_extensions_claimed_under_another_type(self):
        plist = plistlib.loads((ROOT / "resources/macos/Info.plist").read_bytes())
        alternate_extensions = {
            extension
            for item in plist["CFBundleDocumentTypes"]
            if item.get("LSHandlerRank") == "Alternate" and "LSItemContentTypes" not in item
            for extension in item.get("CFBundleTypeExtensions", [])
        }
        self.assertEqual(alternate_extensions, {"md", "markdown"})

    def test_windows_offers_both_markdown_extensions_without_setting_the_default(self):
        script = (ROOT / "scripts/package-windows.nsi").read_text(encoding="utf-8")
        for extension in (".md", ".markdown"):
            with self.subTest(extension=extension):
                self.assertIn(f'!insertmacro RegisterMarkdownExtension "{extension}"', script)
                self.assertIn(f'!insertmacro UnregisterMarkdownExtension "{extension}"', script)
        self.assertIn('Software\\RegisteredApplications" "Velora"', script)
        self.assertIn('\\OpenWithProgids"', script)
        self.assertIn('\\FileAssociations"', script)
        self.assertIn('\\shell\\open\\command" "" \'"$INSTDIR\\velora.exe" "%1"\'', script)
        self.assertNotIn("UserChoice", script)
        self.assertNotRegex(script, r'(?im)^\s*WriteReg\w+\s+\w+\s+"Software\\Classes\\\.[^"\\]+"\s+""')

    def test_windows_desktop_shortcut_is_opt_in_and_removed_by_uninstaller(self):
        script = (ROOT / "scripts/package-windows.nsi").read_text(encoding="utf-8")
        self.assertRegex(script, r'(?m)^Page components$')
        self.assertRegex(script, r'(?m)^Section /o "[^"\n]+" SEC_DESKTOP$')
        self.assertIn('${SectionIsSelected} ${SEC_DESKTOP}', script)
        uninstall = re.search(r'(?ms)^Section "Uninstall"\n(.*?)^SectionEnd$', script)
        self.assertIsNotNone(uninstall)
        self.assertIn('Call un.RemoveDesktopShortcut', uninstall[1])


if __name__ == "__main__":
    unittest.main()
