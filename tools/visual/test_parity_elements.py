import unittest

from parity_elements import match_elements


def capture(nodes=(), panels=None, widgets=None, header=None):
    inventory = {"panels": panels or {}}
    if widgets is not None:
        inventory["native_widgets"] = widgets
    if header:
        inventory["header"] = header
    return {"logical_size": [1440, 900], "inventory": inventory, "a11y": {"nodes": list(nodes)}}


def node(path, role, name, bounds, **details):
    return {"path": path, "role": role, "name": name, "window_bounds": bounds,
            "states": ["showing", "visible"], **details}


class ElementPairing(unittest.TestCase):
    def test_workspace_pill_uses_the_real_allocation_and_retains_accessible_and_text_bounds(self):
        gtk = [1140, 6, 65, 26]
        gpu = [1145, 11, 65, 26]
        native = [1140, 11, 65, 26]
        glyphs = [1144, 14, 39, 18]
        header = {"rect": [0, 0, 1440, 48], "workspace_switcher": [1130, 3, 231, 40]}
        a = capture([
            node([0], "button", "Sketch", gtk),
            node([0, 0], "toggle button", "Sketch", gtk, description="Switch to Sketch workspace"),
            node([0, 0, 0], "label", "Sketch", [1140, 6, 49, 26], text_bounds=[1140, 10, 39, 18]),
        ], widgets=[
            {"kind": "GtkToggleButton", "tooltip": "Switch to Sketch workspace", "rect": native, "path": [8]},
            {"kind": "GtkLabel", "label": "Sketch", "rect": native, "text_bounds": glyphs,
             "font_size": 14, "font_weight": 600, "path": [8, 0]},
        ], header=header)
        b = capture([node([1], "toggle button", "Sketch", gpu, id="workspace-switch-builtin:workspace:painter")],
                    header=dict(header, workspace_switcher=[1130, 0, 231, 46]))
        pairs = {p["id"]: p for p in match_elements(a, b)}
        self.assertEqual(set(pairs), {"header/group/header", "header/group/workspace switcher", "header/button/sketch"})
        pill = pairs["header/button/sketch"]
        self.assertEqual((pill["gtk"]["bounds"], pill["gtk"]["a11y_bounds"]), (native, gtk))
        self.assertEqual(pill["gtk"]["text_bounds"], glyphs)
        self.assertEqual(pill["gtk"]["font_size"], 14)
        self.assertTrue(pill["text"])
        self.assertEqual(pairs["header/group/workspace switcher"]["gpu"]["bounds"], [1130, 0, 231, 46])

    def test_number_wrapper_uses_its_own_caption_and_leaves_the_inner_track_separate(self):
        bounds = [5,5,100,36]
        track = [7,31,90,4]
        panels = {"Properties":{"rect":[0,0,150,80]}}
        gtk = capture([], panels, [
            {"kind":"CapyNumberControl","id":"property-opacity","tooltip":"Transparency","path":[0],"rect":bounds},
            {"kind":"GtkLabel","classes":["number-title"],"label":"Opacity","path":[0,0],"rect":[5,5,50,16]},
            {"kind":"GtkScale","path":[0,1],"rect":track}])
        gpu = capture([], {"Properties":{**panels["Properties"],"elements":[
            {"kind":"slider","text":"Opacity","rect":bounds},{"kind":"slider","rect":track}]}})
        pairs = match_elements(gtk,gpu)
        self.assertEqual([(p["gtk"]["bounds"],p["gpu"]["bounds"]) for p in pairs if p["role"]=="slider"],
                         [(track,track),(bounds,bounds)])
        self.assertEqual(next(p["gtk"]["native_id"] for p in pairs if p["id"]=="properties/slider/opacity"),
                         "property-opacity")

    def test_role_alias_requires_one_peer_on_both_sides_and_agreement_on_name_and_geometry(self):
        bounds = [2,4,100,36]
        panel = {"rect":[0,0,180,200]}
        def candidates(gtk_bounds, gpu_controls):
            gtk = capture([],{"Tool settings":panel},[
                {"kind":"CapyNumberControl","path":[i],"tooltip":"Strength","rect":b} for i,b in enumerate(gtk_bounds)])
            gpu = capture([],{"Tool settings":{**panel,"elements":[
                {"kind":"slider","text":name,"rect":b} for name,b in gpu_controls]}})
            return [p for p in match_elements(gtk,gpu) if p["role"]!="panel"]
        for native, painted in [
            ([bounds,bounds],[("Strength",bounds)]), ([bounds],[("Strength",bounds),("Strength",bounds)]),
            ([bounds],[("Opacity",bounds)]), ([bounds],[("Strength",[2,29,100,5])])]:
            with self.subTest(native=native,painted=painted):
                self.assertTrue(all(not p["gtk"] or not p["gpu"] for p in candidates(native,painted)))

    def test_document_title_and_dock_handle_require_native_identity_and_keep_real_ink_and_text(self):
        rect, dock = [600,6,240,36],[328,48,6,846]
        hdr = {"rect":[0,0,1440,48]}
        gtk = capture([],widgets=[
            {"kind":"GtkLabel","path":[0],"id":"single-document-title","label":"Study · 4 × 8","rect":rect},
            {"kind":"LayerDockSurface","path":[1],"rect":[0,48,1440,852]},
            {"kind":"GtkBox","classes":["drag-immediate"],"path":[1,0],"tooltip":"Resize dock","rect":dock},
            {"kind":"GtkSeparator","path":[1,1],"rect":[15,203,56,1]}], header=hdr)
        gpu = capture([node([0],"tab","Study · 8 × 4",rect,id="drawing-tab-7"),
                       node([1],"separator","divider-11",dock,id="divider-11")],header=hdr)
        pairs = {p["id"]:p for p in match_elements(gtk,gpu)}
        title = pairs["header/tab/study"]
        self.assertEqual((title["gtk"]["text"],title["gpu"]["text"]),("Study · 4 × 8","Study · 8 × 4"))
        self.assertTrue(title["text"])
        handle = pairs["workspace/separator/divider-11"]
        self.assertEqual((handle["gtk"]["bounds"],handle["gpu"]["bounds"]),(dock,dock))
        self.assertNotIn("geometry_only",handle)
        self.assertIsNone(pairs["workspace/separator/(unnamed)"]["gpu"])

    def test_transparent_divider_tile_retains_its_accessible_owner_on_the_actual_line(self):
        tile, rule = [372,48,8,36], [375,57,1,18]
        panel = {"rect":[0,40,600,100]}
        gtk = capture([node([0],"button","Divider",tile),node([0,0],"separator","",rule)],
                      {"Commands":panel}, [
            {"kind":"GtkButton","classes":["toolbar-divider"],"path":[0],"id":"tile-58","tooltip":"Divider","rect":tile},
            {"kind":"GtkSeparator","path":[0,0],"rect":rule}])
        gpu = capture([],{"Commands":{**panel,"elements":[{"kind":"separator","rect":[375.5,57,1,18]}]}})
        rows = [r for r in match_elements(gtk,gpu) if r["role"]!="panel"]
        self.assertEqual(len(rows),1)
        self.assertEqual((rows[0]["role"],rows[0]["gtk"]["bounds"],rows[0]["gpu"]["bounds"]),
                         ("separator",rule,[375.5,57,1,18]))
        self.assertEqual(rows[0]["gtk"]["native_wrappers"],[
            {"kind":"GtkButton","role":"button","bounds":tile,"source":"a11y+native","native_id":"tile-58",
             "accessible_name":"Divider","a11y_bounds":tile}])
        absent = [p for p in match_elements(gtk,capture([],{"Commands":panel})) if p["role"]=="separator"]
        self.assertIsNone(absent[0]["gpu"])

    def test_rail_rule_requires_one_coincident_painted_line_of_the_same_orientation(self):
        rect = [1407,127,18,1]
        gtk = capture([], widgets=[{"kind":"GtkSeparator","path":[0],"rect":rect}])
        gpu = capture()
        for rules, matched in [([rect],True), ([[1407,133,18,1]],False), ([[1407,127,1,18]],False),
                               ([rect, [1407,128,18,1]],False)]:
            with self.subTest(rules=rules):
                gpu["inventory"]["rail_separators"] = rules
                pairs = match_elements(gtk,gpu)
                self.assertEqual(sum(bool(p["gtk"] and p["gpu"]) for p in pairs),int(matched))
                self.assertEqual(sum(p["gpu"] is not None for p in pairs),len(rules))

    def test_inline_scale_has_native_paint_accessible_bounds_and_a_separate_editor(self):
        panel = {"Layers":{"rect":[1150,529,242,365]}}
        rect, ax, edit = [1274,569,58,26],[1268,565,58,26],[1338,569,48,26]
        wrapper = [1274,569,112,26]
        gtk = capture([node([2],"slider","",ax)],panel,[
            {"kind":"CapyNumberControl","path":[8],"classes":["number-inline"],"rect":wrapper,"tooltip":"Layer opacity"},
            {"kind":"GtkScale","path":[8,0],"rect":rect},
            {"kind":"GtkButton","path":[8,1],"panel":"Layers","classes":["number-value"],"tooltip":"Edit Layer Opacity","rect":edit}])
        gpu = capture([node([0],"slider","Opacity",rect,id="layer-opacity-slider"),
                       node([1],"text","Edit opacity",edit,id="layer-opacity")],panel)
        rows = {r["id"]:r for r in match_elements(gtk,gpu)}
        scale = rows["layers/slider/opacity"]["gtk"]
        self.assertEqual((scale["bounds"],scale["a11y_bounds"],scale["native_wrappers"][0]["bounds"]),
                         (rect,ax,wrapper))
        self.assertEqual(rows["layers/entry/edit opacity"]["gtk"]["bounds"],edit)
        self.assertFalse(any("capynumbercontrol" in k for k in rows))
        gtk["inventory"]["native_widgets"].pop()
        self.assertTrue(any(r["role"]=="capynumbercontrol" for r in match_elements(gtk,gpu)))

    def test_navigator_canvas_owns_anonymous_paint_only_at_its_own_allocation(self):
        rect = [10,100,150,90]
        panel = {"Navigator":{"rect":[0,60,200,240]}}
        canvas = node([0],"canvas","Navigator overview",rect,id="navigator-overview")
        gtk = capture([],panel,[{"kind":"CapyNavigatorOverview","path":[2],"id":"navigator-overview","rect":rect}])
        gpu = capture([canvas],{"Navigator":{**panel["Navigator"],"elements":[
            {"kind":"custom_drawing","rect":rect},{"kind":"custom_drawing","rect":[10,210,80,20]}]}})
        rows = {r["id"]:r for r in match_elements(gtk,gpu)}
        self.assertEqual(rows["navigator/canvas/navigator overview"]["gpu"]["source"],"a11y+inventory")
        self.assertIsNone(rows["navigator/drawing/(unnamed)"]["gtk"])

    def test_symbolic_button_paint_requires_the_same_native_glyph_and_a_unique_mounted_target(self):
        rect = [2,5,26,26]
        panel = {"rect":[0,0,120,100]}
        gtk = capture([node([0],"button","Shadows",rect)],{"Histogram":panel},[
            {"kind":"GtkButton","path":[0],"tooltip":"Shadows","rect":rect},
            {"kind":"GtkImage","path":[0,0],"icon":"layer-tonal-shadows-symbolic","rect":[7,10,16,16]}])
        for glyph, matched in [("layer-tonal-shadows-symbolic",True),("layer-tonal-highlights-symbolic",False)]:
            with self.subTest(glyph=glyph):
                gpu = capture([node([0],"button","Shadows",rect)],{"Histogram":{**panel,"elements":[
                    {"kind":"toggle","text":glyph,"rect":rect}]}})
                rows = {r["id"]:r for r in match_elements(gtk,gpu)}
                self.assertEqual(rows["histogram/button/shadows"]["gpu"]["source"],
                                 "a11y+inventory" if matched else "a11y")
                self.assertEqual("histogram/button/"+glyph in rows, not matched)

    def test_anonymous_toggle_uses_one_mounted_checkbox_and_keeps_an_orphan_paint(self):
        rect, other = [5,5,120,26], [5,40,120,26]
        panel = {"rect":[0,0,150,100]}
        gtk = capture([node([0],"check box","Log counts",rect)],{"Histogram":panel})
        gpu = capture([node([0],"check box","Log counts",rect)],{"Histogram":{**panel,"elements":[
            {"kind":"toggle","rect":rect},{"kind":"toggle","rect":other}]}})
        rows = {r["id"]:r for r in match_elements(gtk,gpu)}
        self.assertEqual(rows["histogram/checkbox/log counts"]["gpu"]["source"],"a11y+inventory")
        self.assertEqual(rows["histogram/button/(unnamed)"]["gpu"]["bounds"],other)

    def test_two_opacity_sliders_cannot_cross_panel_boundaries(self):
        panels = {"Layers": {"rect": [1150, 529, 242, 365]}, "Properties": {"rect": [1150, 280, 242, 243]}}
        a = capture([node([0], "slider", "", [1268, 565, 58, 26])], panels)
        b = capture([node([0], "slider", "Opacity", [1194, 408, 114, 16], id="layer-opacity-slider"),
                     node([1], "slider", "Opacity", [1274, 571, 113, 26], id="layer-opacity-slider")], panels)
        pairs = {p["id"]: p for p in match_elements(a, b)}
        self.assertEqual(pairs["layers/slider/opacity"]["gtk"]["bounds"], [1268, 565, 58, 26])
        self.assertIsNone(pairs["properties/slider/opacity"]["gtk"])
        self.assertFalse(pairs["layers/slider/opacity"]["text"])

    def test_repeated_same_name_is_never_deduplicated_across_siblings(self):
        def rows(positions):
            return capture([node([i], "button", "Visibility", [2, y, 12, 12]) for i, y in enumerate(positions)])
        pairs = match_elements(rows([10, 40, 70]), rows([11, 71]))
        self.assertEqual([(r["gtk"]["bounds"][1], r["gpu"] and r["gpu"]["bounds"][1]) for r in pairs],
                         [(10, 11), (40, None), (70, 71)])

    def test_unmatched_inventory_paint_remains_visible_but_button_glyph_belongs_to_the_button(self):
        panel = [0, 100, 160, 320]
        b = capture([node([0], "button", "Save", [10, 120, 40, 30])], {
            "Commands": {"rect": panel, "elements": [{"kind":"icon","text":"disk","rect":[20, 125, 16, 16]},
                                                       {"kind":"custom_drawing","rect":[10, 180, 50, 40]}]}})
        a = capture([node([0], "button", "Save", [10, 120, 40, 30])], {"Commands": {"rect": panel}})
        pairs = {p["id"]: p for p in match_elements(a, b)}
        button = pairs["commands/button/save"]
        self.assertFalse(button["text"])
        self.assertEqual(button["gpu"]["paint_parts"][0]["name"], "disk")
        self.assertIsNone(pairs["commands/drawing/(unnamed)"]["gtk"])


    def test_reordered_layers_keep_visibility_controls_with_their_own_row(self):
        def layers(names):
            nodes = []
            for i, name in enumerate(names):
                y = 25 + i*40
                nodes += [node([i], "list item", name+" layer row", [0,y,300,32]),
                          node([i,0], "button", "Visibility", [5,y,24,24])]
            return capture(nodes, {"Layers": {"rect": [0,0,300,400]}})
        pairs = {p["id"]: p for p in match_elements(layers(["Ink","Paper"]),layers(["Paper","Ink"]))}
        visible = pairs["layers/row ink/button/visibility"]
        self.assertEqual([visible[h]["bounds"][1] for h in ("gtk","gpu")], [25,65])
        self.assertIn("layers/panel/layers", pairs)

    def test_partial_scroll_child_is_sampled_in_its_viewport_only(self):
        nodes = [node([0], "scroll pane", "", [0,0,100,100]),
                 node([0,0], "button", "Visible brush", [4,80,70,70]),
                 node([0,0,0], "image", "", [4,80,70,70]),
                 node([0,1], "label", "Offscreen brush", [4,105,70,30])]
        panels = {"Brushes": {"rect": [0,0,100,101]}, "ToolSettings":{"rect":[0,101,100,100]}}
        same = capture(nodes, panels)
        pairs = {p["id"]: p for p in match_elements(same,same)}
        button = pairs["brushes/button/visible brush"]["gtk"]
        self.assertEqual(button["bounds"], [4,80,70,20])
        self.assertEqual(button["a11y_bounds"], [4,80,70,70])
        self.assertEqual(button["paint_parts"][0]["bounds"], [4,80,70,20])
        self.assertFalse(any("offscreen brush" in key for key in pairs))

    def test_tile_uses_mounted_identity_and_compares_its_glyph_apart_from_its_badge(self):
        panels = {"Toolbar": {"rect": [0,0,100,100]}}
        gtk = capture([node([0],"button","Pen (P)",[4,4,36,36])], panels,
                      [{"kind":"GtkButton","id":"tile-34","tooltip":"Pen (P)","rect":[4,4,36,36]},
                       {"kind":"GtkImage","icon":"pen","rect":[4,4,36,36],"paint_rect":[10,10,24,24]},
                       {"kind":"GtkImage","icon":"layer-tool-group-symbolic","rect":[24,24,16,16]}])
        gpu = capture([node([1],"button","Current pen",[4,4,36,36],id="tile-toolbar-34")],
                      {"Toolbar":{"rect":[0,0,100,100],"elements":[
                          {"kind":"icon","text":"pen","rect":[14,14,16,16]},
                          {"kind":"icon","text":"layer-tool-group-symbolic","rect":[28,28,8,8]}]}})
        pairs = {p["id"]: p for p in match_elements(gtk,gpu)}
        button = pairs["toolbar/button/current pen"]
        self.assertEqual(button["gtk"]["accessible_name"],"Pen (P)")
        for suffix in ("main glyph","group badge"):
            self.assertIsNotNone(pairs["toolbar/button/current pen/icon/"+suffix]["gtk"])
            self.assertIsNotNone(pairs["toolbar/button/current pen/icon/"+suffix]["gpu"])
        self.assertEqual(pairs["toolbar/button/current pen/icon/main glyph"]["gtk"]["bounds"],[10,10,24,24])

    def test_edit_colour_launch_button_and_numeric_edit_have_separate_roles(self):
        real = capture([node([0],"button","Edit Color",[10,10,20,20],description="Edit Color…"),
                        node([1],"button","100 %",[20,50,40,26],description="Edit Layer opacity")],
                       {"Layers":{"rect":[0,40,100,80]}})
        pairs = {p["id"]:p for p in match_elements(real,real)}
        self.assertIn("workspace/button/edit color",pairs)
        self.assertIn("layers/entry/edit opacity",pairs)

    def test_work_area_is_distinct_from_the_full_canvas_host_and_keeps_overlays(self):
        rect=[0,0,1440,900]
        gtk=capture([node([0],"image","",rect),node([1],"scroll bar","Vertical",[100,100,8,280])],
                    widgets=[{"kind":"GtkGLArea","id":"drawing-canvas","rect":rect}])
        gpu=capture([node([0],"panel","Drawing canvas",rect,id="drawing-canvas")])
        gpu["inventory"]["work_area"]=[105,95,1100,600]
        pairs={p["id"]:p for p in match_elements(gtk,gpu)}
        self.assertIsNone(pairs["workspace/canvas/drawing canvas"]["gtk"])
        self.assertIn("workspace/canvas/canvas host",pairs)
        self.assertIn("workspace/scroll bar/vertical",pairs)
        gtk["inventory"]["work_area"]=[100,90,1100,600]
        pairs={p["id"]:p for p in match_elements(gtk,gpu)}
        self.assertNotIn("workspace/canvas/canvas host",pairs)
        drawing=pairs["workspace/canvas/drawing canvas"]
        self.assertEqual(drawing["gtk"]["bounds"],[100,90,1100,600])
        self.assertEqual(drawing["gpu"]["a11y_bounds"],rect)
        self.assertEqual(drawing["gtk"]["a11y_bounds"],rect)

    def test_final_display_text_run_supplies_real_comparison_region_and_font(self):
        sample=capture([node([0],"toggle button","Paint",[60,4,80,36],
                             id="workspace-switch-builtin:workspace:illustrator")],
                       header={"rect":[0,0,1440,48]})
        sample["inventory"]["text_runs"]=[{"text":"Paint","rect":[72,12,45,18],
                                          "font_family":"sans-serif","font_size":14,"font_weight":400}]
        pill=next(p["gpu"] for p in match_elements(sample,sample) if p["id"]=="header/button/paint")
        self.assertEqual(pill["text_bounds"],[72,12,45,18])
        self.assertEqual((pill["font_family"],pill["font_size"],pill["font_weight"]),("sans-serif",14,400))

    def test_native_menu_toggle_and_preview_content_do_not_add_visible_controls(self):
        menu = [53,11,41,26]
        brush = [94,92,226,54]
        base = [
            {"kind":"GtkMenuButton","path":[0],"tooltip":"File","rect":menu},
            {"kind":"GtkButton","path":[1],"id":"brush-1","classes":["brush-choice"],"rect":brush},
            {"kind":"GtkLabel","path":[1,0,2,2],"label":"G-Pen","rect":[256,120,58,26]},
            {"kind":"GtkToggleButton","path":[2],"tooltip":"Independent toggle","rect":[4,200,40,20]},
        ]
        children = [
            {"kind":"GtkToggleButton","path":[0,0],"rect":menu},
            {"kind":"CapyPreviewRow","path":[1,0],"rect":[100,92,214,54]},
        ]
        nodes = [node([0],"button","File",menu),node([1],"button","G-Pen",brush)]
        panels = {"Brushes":{"rect":[86,48,242,278]}}
        pairs = match_elements(capture(nodes,panels,base+children,header={"rect":[0,0,1440,48]}),
                               capture(nodes,panels,base,header={"rect":[0,0,1440,48]}))
        self.assertTrue(all(p["gtk"] and p["gpu"] for p in pairs))
        buttons = {p["id"]:p["gtk"]["bounds"] for p in pairs if p["role"]=="button"}
        self.assertEqual(buttons, {"header/button/file":menu,"brushes/button/g-pen":brush,
                                   "workspace/button/independent toggle":[4,200,40,20]})

    def test_tab_bar_allocation_and_row_ancestry_identify_the_same_native_tab(self):
        bounds = [86,48,95,36]
        panel = {"Brushes":{"rect":[86,48,242,278]}}
        gtk = capture([node([0],"page tab","Tool Set",bounds)],panel,[
            {"kind":"CapyPanelTabBar","path":[0],"rect":[86,48,242,36]},
            {"kind":"GtkButton","path":[0,1],"tooltip":"Tool Set","rect":bounds}])
        gtk["inventory"]["tabs"]={"Brushes":bounds}
        gpu = capture([node([1],"page tab","Tool Set",bounds,id="panel-tab-brushes")],panel)
        pairs = match_elements(gtk,gpu)
        self.assertTrue(all(p["gtk"] and p["gpu"] for p in pairs))
        self.assertIn("brushes/tab/tool set",[p["id"] for p in pairs])

    def test_native_owner_links_shifted_image_and_shared_button_id_to_actual_paint(self):
        area = {"Navigator":{"rect":[1150,48,242,226]}}
        ax = [1166,248,35,26]
        actual = [1158,240,35,26]
        ink = [1168.5,251.5,13,3]
        gtk = capture([node([0],"button","Zoom out (Ctrl+-)",ax),node([0,0],"image","",ax)],area,[
            {"kind":"GtkButton","path":[1],"id":"navigator-ZoomOut","tooltip":"Zoom out (Ctrl+-)","rect":actual},
            {"kind":"GtkImage","path":[1,0],"id":"layer-minus-symbolic","rect":actual,"paint_rect":ink}])
        gpu = capture([node([0],"button","Zoom out",actual,id="navigator-ZoomOut")],{
            "Navigator":{"rect":area["Navigator"]["rect"],"elements":[
                {"kind":"button","text":"minus","rect":actual},
                {"kind":"icon","text":"minus","rect":actual}]}})
        pairs = match_elements(gtk,gpu)
        self.assertEqual([p["id"] for p in pairs],["navigator/button/zoom out","navigator/panel/navigator"])
        button = pairs[0]
        self.assertEqual(button["gtk"]["paint_parts"][0]["bounds"],ink)
        self.assertEqual(button["gtk"]["paint_parts"][0]["a11y_bounds"],ax)
        self.assertEqual(button["gpu"]["paint_name"],"minus")
        self.assertEqual(button["gtk"]["accessible_name"],"Zoom out (Ctrl+-)")

    def test_unique_control_ids_survive_duplicate_labels_and_reordered_controls(self):
        def arm(ids):
            return capture([node([i],"button","Opacity",[5,20*i,80,18],id=key) for i,key in enumerate(ids)])
        pairs = match_elements(arm(["layer-a","layer-b"]), arm(["layer-b","layer-a"]))
        self.assertEqual([(p["gtk"]["accessible_id"],p["gpu"]["accessible_id"]) for p in pairs],
                         [("layer-a","layer-a"),("layer-b","layer-b")])

    def test_clipped_brush_uses_its_invisible_label_for_identity_without_judging_invisible_text(self):
        area = {"Brushes":{"rect":[86,48,242,278]}}
        row = [94,316,226,54]
        gtk = capture([node([0],"scroll pane","",[86,84,242,242]),node([0,0],"button","",row),
                       node([0,0,0],"label","Calligraphy Pen",[182,344,126,26])], area,[
            {"kind":"GtkButton","id":"brush-29","path":[1],"classes":["brush-choice"],
             "rect":row,"visible_rect":[94,316,226,10]}])
        gpu = capture([node([0],"button","Calligraphy Pen",[94,316,226,2])],{
            "Brushes":{"rect":area["Brushes"]["rect"],"elements":[{"kind":"list_row","text":"Calligraphy Pen","rect":row}]}})
        pairs = match_elements(gtk,gpu)
        self.assertEqual([p["id"] for p in pairs],["brushes/button/calligraphy pen","brushes/panel/brushes"])
        button = pairs[0]
        self.assertEqual(button["gpu"]["a11y_bounds"],[94,316,226,2])
        self.assertEqual(button["gtk"]["bounds"],button["gpu"]["bounds"])
        self.assertFalse(button["text"])

    def test_foreground_overlay_requires_a_measured_empty_snapshot_to_disappear(self):
        allocation = [0,0,1440,900]
        root = {"kind":"CapyFillGesture","id":"fill-gesture","rect":allocation,"visible_rect":allocation}
        idle = capture(widgets=[dict(root,paint_rect=None)])
        live = capture(widgets=[dict(root,paint_rect=[214,250,184,42])])
        unknown = capture(widgets=[root])
        self.assertEqual(match_elements(idle,idle),[])
        pair, = match_elements(idle,live)
        self.assertIsNone(pair["gtk"])
        self.assertEqual(pair["gpu"]["bounds"],[214,250,184,42])
        unknown_pair, = match_elements(unknown,idle)
        self.assertEqual(unknown_pair["role"],"observation")
        self.assertEqual(unknown_pair["gtk"]["source"],"unmeasured paint")
        from PIL import Image
        from parity_verdict import judge_pair
        im=Image.new("RGB",(20,20),"white")
        result=judge_pair(unknown,idle,im,im,workspace="paint",theme="light",state="default",scale=1,
                          calibration=None,exceptions={})
        observed,=result["elements"]
        self.assertIsNone(observed["gtk_bounds"])
        self.assertEqual(set(observed["metrics"]),{"paint_bounds_observed"})

    def test_separate_native_tooltip_surface_uses_only_its_window_space_observation(self):
        root = node([0,1],"panel","",[0,0,106,32],id="GtkTooltipWindow")
        label = node([0,1,0],"label","Resize dock",[0,0,84,18],text_bounds=[0,0,76,18])
        gtk = capture([root,label])
        gtk["inventory"]["native_tooltip"]=None
        self.assertEqual(match_elements(gtk,capture()),[])
        tip = [1144,548,106,32]
        text = [1152,555,84,18]
        gtk["inventory"]["native_tooltip"]={"text":"Resize dock","rect":tip,"label_rect":text}
        gpu = capture([node([0],"tool tip","Resize dock",tip)])
        pair, = match_elements(gtk,gpu)
        self.assertEqual(pair["id"],"workspace/tooltip/resize dock")
        self.assertEqual(pair["gtk"]["bounds"],pair["gpu"]["bounds"])
        self.assertEqual(pair["gtk"]["text_bounds"],text)
        self.assertEqual(pair["gtk"]["popup_local_accessible_bounds"],[0,0,106,32])
        gpu_only, = match_elements(capture(),gpu)
        self.assertIsNone(gpu_only["gtk"])

    def test_observed_work_area_geometry_and_four_chrome_bands_cover_every_chrome_pixel_once(self):
        frame = [0,0,1440,900]
        box = [334,90,810,804]
        a = capture(widgets=[{"kind":"AdwDialogHost","rect":frame},
                             {"kind":"LayerDockSurface","rect":frame}])
        b = capture()
        for host in (a,b):
            host["inventory"]["viewport"]=frame[2:]
            host["inventory"]["work_area"]=box
        pairs = {p["id"]:p for p in match_elements(a,b)}
        self.assertTrue(pairs["workspace/canvas/drawing canvas"]["geometry_only"])
        bands = {k:p["gtk"]["bounds"] for k,p in pairs.items() if p["role"]=="chrome"}
        self.assertEqual(bands,{"workspace/chrome/top":[0,0,1440,90],"workspace/chrome/bottom":[0,894,1440,6],
                                "workspace/chrome/left":[0,90,334,804],"workspace/chrome/right":[1144,90,296,804]})
        self.assertEqual(sum(r[2]*r[3] for r in bands.values())+box[2]*box[3],1440*900)
        self.assertTrue(all(p["gtk"] and p["gpu"] for p in pairs.values()))
        b["inventory"]["work_area"]=[0,0,1440,900]
        changed = {p["id"]:p for p in match_elements(a,b)}
        self.assertIsNone(changed["workspace/chrome/left"]["gpu"])
        self.assertEqual(changed["workspace/canvas/drawing canvas"]["gpu"]["bounds"],frame)

    def test_chrome_verdict_reports_ui_pixels_and_canvas_geometry_independently(self):
        from PIL import Image, ImageDraw
        from parity_verdict import judge_pair
        frame = [100,100]
        a = capture()
        a["logical_size"]=frame
        a["inventory"].update(viewport=frame,work_area=[20,20,60,60])
        b = capture()
        b["logical_size"]=frame
        b["inventory"].update(a["inventory"])
        original = Image.new("RGB",frame,"white")
        changed = original.copy()
        ImageDraw.Draw(changed).rectangle([20,20,79,79],fill="red")
        def report():
            result = judge_pair(a,b,original,changed,workspace="paint",theme="light",state="default",scale=1,
                                calibration=None,exceptions={})
            return {e["id"]:e for e in result["elements"]}
        initial = report()
        self.assertTrue(all(e["status"]=="pass" for e in initial.values()))
        self.assertEqual(set(initial["workspace/canvas/drawing canvas"]["metrics"]),{"bounds_px"})
        ImageDraw.Draw(changed).rectangle([1,1,12,12],fill="blue")
        self.assertEqual(report()["workspace/chrome/top"]["status"],"fail")
        b["inventory"]["work_area"]=[22,20,60,60]
        displaced = report()["workspace/canvas/drawing canvas"]
        self.assertEqual(displaced["metrics"]["bounds_px"]["value"],2)
        self.assertEqual(displaced["status"],"fail")

    def test_vertical_native_slider_has_a_shared_tile_and_a_distinct_live_track(self):
        body=[6,441,54,222]
        gtrack=[6,451,54,202]
        btrack=[6,449,54,206]
        panel="CustomToolbar(19)"
        gtk=capture([node([0],"slider","Strength slider",gtrack)],{panel:{"rect":body}},[
            {"kind":"CapyToolbarComponent","path":[1],"panel":panel,"rect":body},
            {"kind":"GtkScale","id":"component-slider-18","path":[1,0],"panel":panel,"rect":gtrack}])
        gpu=capture([node([0],"slider","Brush opacity",btrack,id="toolbar-strength-18-slider")],{
            panel:{"rect":body,"elements":[{"kind":"slider","text":"100 %","rect":body}]}})
        pairs={e["id"]:e for e in match_elements(gtk,gpu)}
        tile=pairs["customtoolbar(19)/group/brush opacity"]
        self.assertEqual([tile[k]["bounds"] for k in ("gtk","gpu")],[body,body])
        track=pairs["customtoolbar(19)/slider/brush opacity"]
        self.assertEqual([track[k]["bounds"] for k in ("gtk","gpu")],[gtrack,btrack])
        self.assertEqual(track["gtk"]["accessible_name"],"Strength slider")

    def test_managed_colour_pair_is_the_actual_brush_button_drawing(self):
        bounds=[1328,8,48,48]
        a=capture([node([0],"button","Brush color",bounds)],widgets=[
            {"kind":"GtkButton","path":[1],"tooltip":"Brush color","rect":bounds},
            {"kind":"CapyManagedColorPair","path":[1,0],"id":"layer-colors-symbolic","rect":bounds}],
            header={"rect":[0,0,1440,64]})
        b=capture([node([0],"button","Brush color",bounds)],header={"rect":[0,0,1440,64]})
        pairs={e["id"]:e for e in match_elements(a,b)}
        self.assertTrue(all(e["gtk"] and e["gpu"] for e in pairs.values()))
        self.assertEqual(pairs["header/button/brush color"]["gtk"]["paint_parts"][0]["role"],"drawing")


if __name__ == "__main__":
    unittest.main()
