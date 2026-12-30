package theme

import "testing"

func TestAllIconsParseClean(t *testing.T) {
	for k := range iconPaths {
		s := iconSVG(k)
		if s == nil {
			t.Fatalf("nil icon %s", k)
		}
		if u := s.Unsupported(); len(u) > 0 {
			t.Fatalf("icon %s unsupported elements: %v", k, u)
		}
	}
}
