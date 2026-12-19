package main

import (
	"net/url"
	"path/filepath"
	"testing"
)

func TestCompilerFilePath(t *testing.T) {
	// Match cmd/compile/internal/logopt.uriIfy even when this test runs on Unix.
	windows := "D:/a/Go project/ü/record.go"
	generated := (&url.URL{Scheme: "file", Path: windows}).String()
	for raw, want := range map[string]string{
		generated: windows,
		"file:///D:/a/Go%20project/%C3%BC/record.go": windows,
		"file://c:/src/record.go":                    "c:/src/record.go",
		"file:///src/a%23b.go":                       "/src/a#b.go",
		"file://buildhost/src/record.go":             "",
		"file://user@D:/src/record.go":               "",
		"file://1:/src/record.go":                    "",
		"file://D:80/src/record.go":                  "",
		"file:///src/bad%zz.go":                      "",
	} {
		if got := compilerFilePath(raw); got != want {
			t.Errorf("%q resolved to %q, want %q", raw, got, want)
		}
	}
}

func TestCompilerProjectBoundary(t *testing.T) {
	root := t.TempDir()
	for _, tc := range []struct{ file, want string }{
		{"src/record.go", "src/record.go"},
		{"../record.go", ""},
		{"src/record.txt", ""},
	} {
		path := filepath.Join(root, tc.file)
		uri := (&url.URL{Scheme: "file", Path: filepath.ToSlash(path)}).String()
		for _, raw := range []string{path, uri} {
			if got := projectPath(root, raw); got != tc.want {
				t.Errorf("%q mapped to %q, want %q", raw, got, tc.want)
			}
		}
	}
}
