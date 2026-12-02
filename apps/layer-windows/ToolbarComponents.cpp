#include "pch.h"
#include "ToolbarComponents.h"
#include "StampPreview.h"
#include "WorkspaceGeometry.h"
#include "NativeMenus.h"
#include "RangeControl.h"
#include "NativeJson.h"
#include "PointerGesture.h"
#include "EffectControls.h"
#include <winrt/Microsoft.UI.Xaml.Shapes.h>
#include <winrt/Microsoft.UI.Xaml.Media.Imaging.h>
#include <optional>
#include <array>
#include <limits>

using namespace CapyUi;
namespace Shapes=Microsoft::UI::Xaml::Shapes;
namespace NativeInput=Microsoft::UI::Input;
using winrt::Windows::Foundation::Point;

namespace {
J copy(J const& value){return J::Parse(value.Stringify());}
double textWidth(std::shared_ptr<WorkspaceData> const& data,hstring const& text){
    auto measure=label(data,text,false,false);measure.Measure({std::numeric_limits<float>::infinity(),32});
    return measure.DesiredSize().Width;
}
hstring eights(hstring const& text){
    std::wstring value=text.c_str();for(auto& ch:value)if(ch>=L'0'&&ch<=L'9')ch=L'8';return hstring(value);
}
bool inside(winrt::Windows::Foundation::IInspectable const& original,UIElement const& ancestor){
    for(auto node=original.try_as<DependencyObject>();node;node=VisualTreeHelper::GetParent(node))
        if(node==ancestor)return true;
    return false;
}
winrt::Windows::UI::Color alpha(winrt::Windows::UI::Color value,uint8_t a){value.A=a;return value;}
PathGeometry sliderTrack(double width,double height,bool vertical,bool opacity){
    double length=(vertical?height:width)-12,narrow=opacity?8:2.5,cross=(vertical?width:height)*.5;
    auto point=[&](double along,double across){return vertical?Point{float(cross+across),float(length+6-along)}:Point{float(along+6),float(cross+across)};};
    PathFigure figure;figure.IsClosed(true);figure.IsFilled(true);figure.StartPoint(point(0,-narrow));
    auto line=[&](double along,double across){LineSegment part;part.Point(point(along,across));figure.Segments().Append(part);};
    auto arc=[&](double along,double across,double alongRadius,double crossRadius){ArcSegment part;part.Point(point(along,across));part.Size(vertical?Windows::Foundation::Size{float(crossRadius),float(alongRadius)}:Windows::Foundation::Size{float(alongRadius),float(crossRadius)});part.SweepDirection(SweepDirection::Clockwise);figure.Segments().Append(part);};
    line(length-3,-8);arc(length-3,8,3,8);line(0,narrow);arc(0,-narrow,2.25,narrow);
    PathGeometry geometry;geometry.Figures().Append(figure);return geometry;
}
}

struct ToolbarComponent::Impl:std::enable_shared_from_this<Impl>{
    struct Field {
        FrameworkElement row{nullptr};J schema{nullptr};
        std::function<void(J const&)> update;
        std::function<void()> orient;
        std::function<winrt::Windows::Foundation::Size()> natural;
        std::function<void()> dispose;
        int segmented=0;bool action=false,intrinsic=false,worded=false;double across=0;
    };
    struct Contact {Point start;double before;bool moved=false;};
    std::shared_ptr<WorkspaceData> data;
    std::weak_ptr<WorkspaceGestures> gestures;
    hstring panelId,tileStyle,tileLabel;double tileId=0,iconSize=16,tileRadius=SurfaceRadius;
    J control,style,item,model,sliderStyle;
    Canvas root;Border blank;Button more{nullptr};
    J schema{nullptr};std::wstring boundsKey;
    std::vector<Field> fields;
    bool vertical=false,measured=false,standalone=true,text=true,sliders=true;
    double width=0,height=0;
    uint64_t transient=0;

    Canvas sliderRow{nullptr},track{nullptr},marks{nullptr};
    Button cap{nullptr};Border thumb{nullptr};Shapes::Path trackInk{nullptr};Slider access{nullptr};
    StackPanel readout{nullptr},readoutRow{nullptr};TextBlock readoutValue{nullptr},readoutUnit{nullptr},readoutTitle{nullptr};
    J field,spec;double current=0,level=0;bool enabled=false,opacity=false,settingAccess=false;
    std::optional<Contact> contact;
    std::shared_ptr<ControlCapture> sliderCapture;
    std::function<void(J const&)> sliderEdit;
    std::optional<winrt::Windows::System::VirtualKey> sliderKey;double keyBefore=0;
    std::wstring trackKey;hstring marksKey;

    Primitives::Popup preview{nullptr};
    Canvas previewBody{nullptr},stampLayer{nullptr};Image stampImage{nullptr};Shapes::Rectangle fade{nullptr};
    TextBlock caption{nullptr};Grid captionSlot{nullptr};Button bookmark{nullptr};Border previewFrame{nullptr};double bookmarkIcon=0;
    J stamp;uint64_t stampRequest=0;std::optional<bool> bookmarkSelected;
    Microsoft::UI::Dispatching::DispatcherQueueTimer stampTimer{nullptr};bool stampBusy=false;
    UIElement outsideHost{nullptr};winrt::Windows::Foundation::IInspectable outside{nullptr};
    UIElement editHost{nullptr};winrt::Windows::Foundation::IInspectable editOutside{nullptr};

    Flyout editor{nullptr};

    void init(J const& panel,J const& tile,J const& presentation){
        panelId=str(panel,L"id");tileId=num(tile,L"id");tileStyle=str(presentation,L"tile_style",L"small");
        iconSize=num(presentation,L"tile_icon_size",16);tileRadius=num(presentation,L"tile_corner_radius",SurfaceRadius);tileLabel=str(tile,L"label");
        control=object(tile,L"control");standalone=str(control,L"kind")!=L"tool_options";
        auto preferences=object(control,L"style");text=flag(preferences,L"text",true);sliders=flag(preferences,L"sliders",true);
        style=toolbarUi(data->localization.get(),O({{L"type",S(L"style")},{L"style",S(tileStyle)}})).GetObject();
        item=O({{L"kind",S(L"tile")},{L"panel",S(panelId)},{L"tile",N(tileId)}});
        root.Background(clear());
        AutomationProperties::SetAutomationId(root,L"toolbar-component-"+to_hstring(uint32_t(tileId)));
        AutomationProperties::SetName(root,tileLabel);
        auto weak=weak_from_this();
        if(!standalone){
            blank.Background(clear());root.Children().Append(blank);
            if(auto source=gestures.lock())source->Source(blank,J{},item);
            more=button(data,L"",[weak]{if(auto self=weak.lock())self->activate();});
            more.Content(icon(L"more",data->theme(),iconSize));
            copyName(data,more,data->copyCaption(L"tool_controls",L"more_options"),true);
            AutomationProperties::SetAutomationId(more,L"toolbar-more-"+to_hstring(uint32_t(tileId)));
            root.Children().Append(more);
            if(auto source=gestures.lock())source->Source(more,drag(),item,false,{},WorkspaceGestures::Pickup::Hold);
        }
        transient=data->transient([weak]{if(auto self=weak.lock())return self->closePopup();return false;});
        Update(tile);
    }
    ~Impl(){
        if(data)data->transients.erase(transient);
        for(auto& f:fields)if(f.dispose)f.dispose();
        closePopup();unwatchEdit();
    }
    void watchEdit(FrameworkElement const& owner){
        unwatchEdit();
        if(!root.XamlRoot())return;
        editHost=root.XamlRoot().Content();
        editOutside=box_value(PointerEventHandler([weak=weak_from_this(),view=make_weak(owner)](auto&&,PointerRoutedEventArgs const& e){
            auto self=weak.lock();auto field=view.get();
            if(self&&field&&!inside(e.OriginalSource(),field)&&self->more&&inside(FocusManager::GetFocusedElement(field.XamlRoot()),field))self->more.Focus(FocusState::Programmatic);
        }));
        if(editHost)editHost.AddHandler(UIElement::PointerPressedEvent(),editOutside,true);
    }
    void unwatchEdit(){
        if(editHost&&editOutside)editHost.RemoveHandler(UIElement::PointerPressedEvent(),editOutside);
        editHost=nullptr;editOutside=nullptr;
    }
    J drag()const{return O({{L"type",S(L"tile_drag")},{L"item",item}});}
    void activate()const{
        if(auto source=gestures.lock();source&&source->SuppressClick())return;
        data->dispatch(O({{L"type",S(L"activate_tile")},{L"panel",S(panelId)},{L"tile",N(tileId)}}));
    }
    auto edit()const{
        return [data=data,context=copy(object(model,L"context"))](J const& action){
            data->dispatch(O({{L"type",S(L"toolbar_edit")},{L"context",context},{L"action",action}}));
        };
    }
    void send(J const& action)const{
        edit()(action);
    }
    bool closePopup(){
        bool closed=false;
        if(stampTimer){stampTimer.Stop();stampTimer=nullptr;closed=true;}
        stampBusy=false;stamp=J{};
        if(preview){preview.IsOpen(false);preview=nullptr;closed=true;}
        if(outsideHost&&outside)outsideHost.RemoveHandler(UIElement::PointerPressedEvent(),outside);
        outsideHost=nullptr;outside=nullptr;++stampRequest;
        if(editor){editor.Hide();editor=nullptr;closed=true;}
        return closed;
    }
    J schemaFor(J const& component)const{
        auto key=copy(component);
        if(key.HasKey(L"value_label"))key.Remove(L"value_label");
        if(auto value=object(key,L"numeric");value.Size())value.SetNamedValue(L"value",N(0));
        if(key.HasKey(L"bookmarks"))key.Remove(L"bookmarks");
        for(auto option:array(key,L"options")){
            auto entry=option.GetObject();
            if(auto value=object(entry,L"Numeric");value.Size())value.SetNamedValue(L"value",N(0));
            if(auto range=object(entry,L"Range");range.Size())
                for(auto bound:array(range,L"bounds"))bound.GetObject().SetNamedValue(L"value",N(0));
            for(auto kind:{L"Choice",L"Checklist"})if(auto choice=object(entry,kind);choice.Size())
                for(auto choiceItem:array(choice,L"items"))choiceItem.GetObject().SetNamedValue(L"selected",B(false));
            if(auto action=object(entry,L"Action");action.Size()){
                auto state=object(action,L"state");state.SetNamedValue(L"selected",B(false));state.SetNamedValue(L"enabled",B(true));
            }
            if(auto gradient=object(entry,L"Gradient");gradient.Size()){
                if(gradient.HasKey(L"value"))gradient.Remove(L"value");
                if(auto controls=object(gradient,L"gradient");controls.HasKey(L"can_add"))controls.Remove(L"can_add");
            }
        }
        std::function<void(J const&)> strip=[&strip](J const& node){
            if(node.HasKey(L"group_id")&&node.HasKey(L"group"))node.Remove(L"group");
            for(auto field:{L"label",L"title",L"tooltip",L"description",L"disabled_reason",L"hint"})if(node.HasKey(field))node.Remove(field);
            for(auto const& entry:node){auto value=entry.Value();if(value.ValueType()==JsonValueType::Object)strip(value.GetObject());
                else if(value.ValueType()==JsonValueType::Array)for(auto item:value.GetArray())if(item.ValueType()==JsonValueType::Object)strip(item.GetObject());}
        };strip(key);
        return key;
    }
    void Update(J const& tile){
        auto value=object(tile,L"component");if(!value.Size())return;
        auto nextStyle=object(tile,L"slider_style");bool styleChanged=!JsonEqual(nextStyle,sliderStyle);sliderStyle=nextStyle;
        auto nextSchema=O({{L"component",schemaFor(value)},{L"slider_style",sliderStyle}});
        tileLabel=str(tile,L"label");AutomationProperties::SetName(root,tileLabel);
        if(!JsonEqual(nextSchema,schema)){
            bool contextChanged=!JsonEqual(object(model,L"context"),object(value,L"context"));
            if(contextChanged){closePopup();if(sliderCapture)sliderCapture->Cancel();finishSliderKey(true);}
            schema=nextSchema;model=value;
            if(standalone){
                if(!sliderRow||styleChanged){
                    for(auto& field:fields){if(field.dispose)field.dispose();uint32_t index;if(root.Children().IndexOf(field.row,index))root.Children().RemoveAt(index);}
                    fields.clear();buildSlider(tile);
                }else sliderEdit=edit();
            }else{
                auto previous=std::move(fields);fields.clear();
                for(auto option:array(model,L"options")){
                    auto entry=option.GetObject();A one;one.Append(entry);auto key=schemaFor(O({{L"options",one}}));
                    auto found=contextChanged?previous.end():std::find_if(previous.begin(),previous.end(),[&](auto const& field){return field.row&&JsonEqual(field.schema,key);});
                    Field field;
                    if(found!=previous.end()){field=std::move(*found);found->row=nullptr;}
                    else if(entry.HasKey(L"Range"))field=rangeField(object(entry,L"Range"));
                    else if(entry.HasKey(L"Numeric"))field=numericField(object(entry,L"Numeric"));
                    else if(entry.HasKey(L"Choice"))field=choiceField(object(entry,L"Choice"));
                    else if(entry.HasKey(L"Checklist"))field=checklistField(object(entry,L"Checklist"));
                    else if(entry.HasKey(L"Gradient"))field=gradientField(object(entry,L"Gradient"));
                    else field=actionField(object(entry,L"Action"));
                    field.schema=key;fields.push_back(std::move(field));
                }
                for(auto& field:previous)if(field.row){if(field.dispose)field.dispose();uint32_t at;if(root.Children().IndexOf(field.row,at))root.Children().RemoveAt(at);}
                for(uint32_t i=0;i<fields.size();++i){uint32_t at,next=i+2;auto row=fields[i].row;
                    if(root.Children().IndexOf(row,at)){if(at==next)continue;root.Children().RemoveAt(at);}root.Children().InsertAt(next,row);
                }
            }
            measured=false;
        }
        model=value;
        if(standalone)updateSlider();
        else{
            auto options=array(model,L"options");
            for(uint32_t i=0;i<std::min<uint32_t>(options.Size(),uint32_t(fields.size()));++i)fields[i].update(options.GetObjectAt(i));
        }
        if(!measured){layout();measured=true;}
        if(more){
            auto title=data->caption(L"tool_controls",L"more_options");AutomationProperties::SetName(more,title);tooltip(more,title);
            auto facing=drawerFacing(data,item);
            more.Background(facing.empty()?clear():data->glass(L"open_tile"));
            more.CornerRadius(facingCorners(tileRadius*CornerFit,facing));
        }
    }
    void Layout(J const& bounds,bool axisVertical){
        auto key=std::to_wstring(num(bounds,L"width"))+L"x"+std::to_wstring(num(bounds,L"height"))+(axisVertical?L"v":L"h");
        if(key==boundsKey)return;
        boundsKey=key;width=num(bounds,L"width");height=num(bounds,L"height");vertical=axisVertical;
        RectangleGeometry clip;clip.Rect({0,0,float(width),float(height)});root.Clip(clip);
        closePopup();layout();
    }
    void layout(){
        if(!model.Size()||width<=0||height<=0)return;
        for(auto& f:fields)if(f.orient)f.orient();
        if(standalone){layoutSlider();return;}
        blank.Width(width);blank.Height(height);
        auto size=array(style,L"size");double tileW=size.GetNumberAt(0),tileH=size.GetNumberAt(1);
        A sizes;
        for(auto& f:fields){
            A pair;
            if(f.segmented){
                bool stacked=vertical&&width<tileW*f.segmented;
                pair.Append(N(vertical?width:tileW*f.segmented));pair.Append(N(vertical?tileH*(stacked?f.segmented:1):tileH));
            }else if(!vertical&&f.worded){pair.Append(N(f.natural().Width+2*ControlClearance));pair.Append(N(tileH));}
            else if(!f.intrinsic&&(vertical||f.action)){pair.Append(N(tileW));pair.Append(N(tileH));}
            else{auto extent=f.natural();pair.Append(N(extent.Width));pair.Append(N(extent.Height));}
            sizes.Append(pair);
        }
        auto geometry=toolbarUi(data->localization.get(),O({{L"type",S(L"options_layout")},{L"width",N(width)},{L"height",N(height)},
            {L"axis",S(vertical?L"vertical":L"horizontal")},{L"sizes",sizes},{L"button",size},{L"gap",N(num(style,L"gap",2))}})).GetObject();
        place(more,object(geometry,L"more"));
        auto placed=array(geometry,L"fields");
        for(size_t i=0;i<fields.size();++i){
            auto value=i<placed.Size()?placed.GetAt(uint32_t(i)):JsonValue::CreateNullValue();
            bool shown=value.ValueType()==JsonValueType::Object;
            auto focusable=fields[i].action?explained(fields[i].row).as<FrameworkElement>():fields[i].row;
            if(!shown&&focusable.FocusState()!=FocusState::Unfocused)more.Focus(FocusState::Programmatic);
            fields[i].row.Visibility(shown?Visibility::Visible:Visibility::Collapsed);
            if(!shown)continue;
            auto bounds=value.GetObject();
            if(fields[i].worded&&!vertical){
                double across=fields[i].across>0?fields[i].across:data->controlHeight();
                bounds=O({{L"x",N(num(bounds,L"x")+ControlClearance)},{L"y",N(num(bounds,L"y")+(num(bounds,L"height")-across)/2)},
                    {L"width",N(std::max(0.,num(bounds,L"width")-2*ControlClearance))},{L"height",N(across)}});
            }
            place(fields[i].row,bounds);
        }
    }

    void buildSlider(J const& tile){
        trackKey.clear();marksKey=L"";boundsKey.clear();
        auto weak=weak_from_this();
        sliderEdit=edit();field=object(model,L"numeric");
        opacity=str(control,L"kind")!=L"brush_size_slider";
        if(!field.Size())field=O({{L"id",S(!opacity?L"size":L"strength")},{L"label",S(str(tile,L"label"))},
            {L"numeric",toolbarUi(data->localization.get(),O({{L"type",S(L"slider_spec")},{L"control",control}})).GetObject()},{L"value",N(.5)}});
        spec=object(field,L"numeric");current=num(field,L"value");
        Field result;
        sliderRow=Canvas();sliderRow.Background(clear());result.row=sliderRow;
        cap=button(data,str(field,L"label"),[weak]{
            auto self=weak.lock();if(!self)return;
            if(auto source=self->gestures.lock();source&&source->SuppressClick())return;
            self->show();
        });
        cap.Background(clear());cap.Content(nullptr);tooltip(cap,str(field,L"label"));
        cap.Padding({0,0,0,0});cap.BorderThickness({0,0,0,0});
        readout=nullptr;readoutRow=nullptr;readoutValue=nullptr;readoutUnit=nullptr;readoutTitle=nullptr;
        if(flag(sliderStyle,L"show_value")){
            readout=StackPanel();readout.HorizontalAlignment(HorizontalAlignment::Center);readout.VerticalAlignment(VerticalAlignment::Center);
            readoutTitle=label(data,L"");readoutTitle.TextAlignment(TextAlignment::Center);twoLines(readoutTitle);readoutTitle.Opacity(.65);
            readoutValue=label(data,L"");readoutUnit=label(data,L"");readoutUnit.Opacity(.65);
            for(auto text:{readoutValue,readoutUnit}){text.HorizontalAlignment(HorizontalAlignment::Center);text.VerticalAlignment(VerticalAlignment::Center);text.FontWeight(winrt::Windows::UI::Text::FontWeights::Normal());}
            AutomationProperties::SetAutomationId(readoutValue,L"slider-value-"+to_hstring(uint32_t(tileId)));
            AutomationProperties::SetAutomationId(readoutUnit,L"slider-unit-"+to_hstring(uint32_t(tileId)));
            readoutRow=StackPanel();readoutRow.HorizontalAlignment(HorizontalAlignment::Center);
            readoutRow.Children().Append(readoutValue);readoutRow.Children().Append(readoutUnit);
            readout.Children().Append(readoutTitle);readout.Children().Append(readoutRow);cap.Content(readout);
        }
        AutomationProperties::SetAutomationId(cap,L"slider-cap-"+to_hstring(uint32_t(tileId)));
        if(auto source=gestures.lock())source->Source(cap,drag(),item,false,{},WorkspaceGestures::Pickup::Hold);
        track=Canvas();track.Background(clear());track.ManipulationMode(ManipulationModes::None);
        if(auto source=gestures.lock())source->Source(track,J{},item,false,{},WorkspaceGestures::Pickup::Control);
        trackInk=Shapes::Path();trackInk.IsHitTestVisible(false);track.Children().Append(trackInk);
        marks=Canvas();marks.IsHitTestVisible(false);track.Children().Append(marks);
        thumb=Border();thumb.CornerRadius({6*CornerFit,6*CornerFit,6*CornerFit,6*CornerFit});thumb.BorderThickness({1,1,1,1});
        thumb.BorderBrush(data->tint(L"text",153));
        thumb.Background(data->brush(L"thumb"));thumb.IsHitTestVisible(false);track.Children().Append(thumb);
        access=Slider();access.Minimum(0);access.Maximum(1);access.StepFrequency(.001);access.SmallChange(.01);access.LargeChange(.1);
        access.Opacity(0);access.IsHitTestVisible(false);access.IsThumbToolTipEnabled(false);
        AutomationProperties::SetName(access,str(field,L"label"));
        AutomationProperties::SetAutomationId(access,L"component-slider-"+to_hstring(uint32_t(tileId)));
        access.ValueChanged([weak](auto&&,Primitives::RangeBaseValueChangedEventArgs const& e){
            if(auto self=weak.lock();self&&!self->settingAccess&&!self->data->updating&&self->enabled)
                self->change(num(numeric(self->data->localization.get(),self->spec,self->current,O({{L"type",S(L"position")},{L"position",N(e.NewValue())}})),L"value"));
        });
        track.Children().Append(access);
        sliderCapture=captureControl(data,track,[weak](uint32_t,bool cancel,PointerRoutedEventArgs const* event){if(auto self=weak.lock();self&&self->contact){
            auto finished=*self->contact;self->contact.reset();
            if(cancel)self->current=finished.before;
            self->sliderPhase(cancel?L"cancel":L"up",self->current);
            if(cancel||finished.moved)self->closePopup();if(event)event->Handled(true);
        }});
        track.PointerPressed([weak](auto&&,PointerRoutedEventArgs const& e){if(auto self=weak.lock())self->pressed(e);});
        track.PointerMoved([weak](auto&&,PointerRoutedEventArgs const& e){if(auto self=weak.lock())self->moved(e);});
        access.AddHandler(UIElement::PreviewKeyDownEvent(),box_value(KeyEventHandler([weak](auto&&,KeyRoutedEventArgs const& e){if(auto self=weak.lock()){
            using winrt::Windows::System::VirtualKey;auto key=e.Key();
            if(key==VirtualKey::Escape&&self->sliderKey){self->finishSliderKey(true);e.Handled(true);return;}
            if(key!=VirtualKey::Left&&key!=VirtualKey::Right&&key!=VirtualKey::Up&&key!=VirtualKey::Down&&key!=VirtualKey::PageUp&&key!=VirtualKey::PageDown&&key!=VirtualKey::Home&&key!=VirtualKey::End)return;
            if(self->sliderKey&&*self->sliderKey!=key)self->finishSliderKey(false);
            if(!self->sliderKey){self->sliderKey=key;self->keyBefore=self->current;self->sliderPhase(L"down",self->current);}
        }})),true);
        access.KeyUp([weak](auto&&,KeyRoutedEventArgs const& e){if(auto self=weak.lock();self&&self->sliderKey==e.Key())self->finishSliderKey(false);});
        access.LostFocus([weak](auto&&,auto&&){if(auto self=weak.lock())self->finishSliderKey(false);});
        result.dispose=[weak,capture=sliderCapture]{capture->Cancel();if(auto self=weak.lock())self->finishSliderKey(true);};
        track.Unloaded([weak](auto&&,auto&&){if(auto self=weak.lock())self->finishSliderKey(true);});
        sliderRow.Children().Append(cap);sliderRow.Children().Append(track);
        fields.push_back(std::move(result));root.Children().Append(sliderRow);
    }
    double travel()const{return std::max(1.,(vertical?track.Height():track.Width())-12);}
    double position(PointerRoutedEventArgs const& e)const{
        auto p=e.GetCurrentPoint(track).Position();
        double at=vertical?1-(p.Y-6)/travel():(p.X-6)/travel();
        return std::clamp(at,0.,1.);
    }
    void change(double value){
        if(value==current)return;
        current=value;sliderEdit(O({{L"type",S(L"set_tool_setting")},{L"id",S(str(field,L"id"))},{L"value",N(value)}}));
    }
    void sliderPhase(hstring const& phase,double value){
        sliderEdit(O({{L"type",S(L"tool_setting_contact")},{L"id",S(str(field,L"id"))},{L"phase",S(phase)},{L"value",N(value)}}));
    }
    void finishSliderKey(bool cancel){
        if(!sliderKey)return;sliderKey.reset();if(cancel)current=keyBefore;sliderPhase(cancel?L"cancel":L"up",current);
    }
    void pick(PointerRoutedEventArgs const& e,bool snap){
        double at=position(e);
        if(snap){
            A values;for(auto mark:array(model,L"bookmarks"))values.Append(N(num(mark.GetObject(),L"value")));
            change(toolbarUi(data->localization.get(),O({{L"type",S(L"slider_bookmark_value")},{L"control",control},{L"values",values},
                {L"position",N(at)},{L"travel",N(travel())}})).GetNumber());
        }else change(num(numeric(data->localization.get(),spec,current,O({{L"type",S(L"position")},{L"position",N(at)}})),L"value"));
    }
    void pressed(PointerRoutedEventArgs const& e){
        auto p=e.GetCurrentPoint(track);
        if(!enabled||contact||!PointerGesture::PrimaryContact(p))return;
        if(!sliderCapture->Begin(e))return;
        access.Focus(FocusState::Pointer);contact=Contact{p.Position(),current};e.Handled(true);
        sliderPhase(L"down",current);pick(e,true);show();
    }
    void moved(PointerRoutedEventArgs const& e){
        if(!contact||!sliderCapture->Owns(e.Pointer().PointerId()))return;
        auto p=e.GetCurrentPoint(track).Position();e.Handled(true);
        if(!contact->moved&&std::hypot(p.X-contact->start.X,p.Y-contact->start.Y)<3)return;
        contact->moved=true;pick(e,false);
    }
    void updateSlider(){
        auto next=object(model,L"numeric");enabled=next.Size()!=0;
        if(enabled){field=next;spec=object(next,L"numeric");if(!contact)current=num(next,L"value");}
        auto title=enabled?str(next,L"label"):tileLabel;
        AutomationProperties::SetName(cap,title);tooltip(cap,title);AutomationProperties::SetName(access,title);
        auto shown=numeric(data->localization.get(),spec,current,O({{L"type",S(L"format")}}));level=num(shown,L"fill");
        settingAccess=true;access.Value(level);settingAccess=false;
        access.IsEnabled(enabled);AutomationProperties::SetItemStatus(access,str(shown,L"text"));
        cap.IsEnabled(enabled);trackInk.Opacity(enabled?1:.35);thumb.Opacity(enabled?1:92./255.);marks.Opacity(enabled?1:92./255.);
        updateReadout();paintSlider();paintPreview();
    }
    void updateReadout(){
        if(!readout||!(cap.Width()>0)||!(cap.Height()>0))return;
        auto presentation=toolbarUi(data->localization.get(),O({{L"type",S(L"slider_readout")},{L"style",S(tileStyle)},
            {L"axis",S(vertical?L"vertical":L"horizontal")},{L"control",spec},{L"value",N(current)}})).GetObject();
        auto metrics=object(presentation,L"metrics");double gap=num(metrics,L"gap"),inset=num(metrics,L"inset");bool stacked=flag(metrics,L"units_below");
        readoutValue.Text(enabled?str(presentation,L"value"):L"");readoutUnit.Text(enabled?str(presentation,L"unit"):L"");
        readoutRow.Orientation(stacked?Orientation::Vertical:Orientation::Horizontal);readoutRow.Spacing(gap);readout.Spacing(gap);
        double availableWidth=std::max(1.,cap.Width()-2*inset),availableHeight=std::max(1.,cap.Height()-2*inset);
        readoutTitle.Text(str(model,L"value_label"));readoutTitle.FontSize(data->textSize()*.75);readoutTitle.LineHeight(0);
        readoutTitle.MaxWidth(availableWidth);readoutTitle.Visibility(flag(style,L"labeled")?Visibility::Visible:Visibility::Collapsed);
        if(flag(style,L"labeled")){readoutTitle.Measure({float(availableWidth),std::numeric_limits<float>::infinity()});availableHeight=std::max(1.,availableHeight-readoutTitle.DesiredSize().Height-gap);}
        double scale=1.;
        for(int pass=0;pass<5;++pass){
            for(auto text:{readoutValue,readoutUnit}){text.FontSize(data->textSize()*scale);text.LineHeight(0);text.Measure({std::numeric_limits<float>::infinity(),std::numeric_limits<float>::infinity()});}
            auto a=readoutValue.DesiredSize(),b=readoutUnit.DesiredSize();
            double w=stacked?std::max(a.Width,b.Width):a.Width+b.Width+gap,h=stacked?a.Height+b.Height+gap:std::max(a.Height,b.Height);
            double fit=std::min({1.,availableWidth/std::max(1.,w),availableHeight/std::max(1.,h)});
            if(fit>=1.)break;scale*=fit;
        }
    }
    void layoutSlider(){
        auto geometry=toolbarUi(data->localization.get(),O({{L"type",S(L"slider_layout")},{L"width",N(width)},{L"height",N(height)},
            {L"axis",S(vertical?L"vertical":L"horizontal")},{L"style",S(tileStyle)},{L"slider_style",sliderStyle}})).GetObject();
        sliderRow.Width(width);sliderRow.Height(height);
        place(cap,object(geometry,L"cap"));auto bounds=object(geometry,L"track");
        if(readout)readout.Visibility(flag(geometry,L"show_value")?Visibility::Visible:Visibility::Collapsed);
        double x=num(bounds,L"x"),y=num(bounds,L"y"),w=num(bounds,L"width"),h=num(bounds,L"height");
        if(vertical){Canvas::SetLeft(track,2);Canvas::SetTop(track,y+2);track.Width(std::max(0.,width-4));track.Height(std::max(0.,h-4));}
        else{Canvas::SetLeft(track,x+2);Canvas::SetTop(track,2);track.Width(std::max(0.,w-4));track.Height(std::max(0.,height-4));}
        access.Width(track.Width());access.Height(track.Height());
        access.Orientation(vertical?Orientation::Vertical:Orientation::Horizontal);
        marksKey=L"";updateReadout();paintTrack();paintSlider();
    }
    void paintTrack(){
        double w=track.Width(),h=track.Height();
        if(!(w>0)||!(h>0))return;
        auto ink=data->brush(L"text").Color();
        auto key=std::to_wstring(w)+L"x"+std::to_wstring(h)+(vertical?L"v":L"h")+std::to_wstring(ink.R)+L"."+std::to_wstring(ink.G)+L"."+std::to_wstring(ink.B);
        if(key==trackKey)return;trackKey=key;trackInk.Data(sliderTrack(w,h,vertical,opacity));
        if(opacity){LinearGradientBrush fade;fade.StartPoint(vertical?Point{0,1}:Point{0,0});fade.EndPoint(vertical?Point{0,0}:Point{1,0});
            for(auto [position,alpha]:{std::pair{0.,.06},std::pair{1.,.28}}){GradientStop stop;stop.Offset(position);auto color=ink;color.A=uint8_t(std::lround(alpha*255));stop.Color(color);fade.GradientStops().Append(stop);}trackInk.Fill(fade);
        }else{ink.A=56;trackInk.Fill(fill(ink));}
    }
    void paintSlider(){
        double span=travel();
        if(vertical){thumb.Width(28);thumb.Height(12);Canvas::SetLeft(thumb,(track.Width()-28)/2);Canvas::SetTop(thumb,span*(1-level));}
        else{thumb.Width(12);thumb.Height(28);Canvas::SetLeft(thumb,span*level);Canvas::SetTop(thumb,(track.Height()-28)/2);}
        bool follows=false;for(auto value:array(model,L"bookmarks"))follows=follows||flag(value.GetObject(),L"selected");
        auto key=array(model,L"bookmarks").Stringify()+to_hstring(span)+(vertical?L"v":L"h")+(follows?to_hstring(level):L"");
        if(key==marksKey)return;
        marksKey=key;marks.Children().Clear();
        for(auto value:array(model,L"bookmarks")){
            auto mark=value.GetObject();bool chosen=flag(mark,L"selected");double at=chosen?level:num(mark,L"fill");
            Border line;line.CornerRadius({1,1,1,1});line.Background(data->brush(chosen?L"panel":L"text"));
            if(vertical){line.Width(14);line.Height(2);Canvas::SetLeft(line,(track.Width()-14)/2);Canvas::SetTop(line,6+span*(1-at)-1);}
            else{line.Width(2);line.Height(14);Canvas::SetLeft(line,6+span*at-1);Canvas::SetTop(line,(track.Height()-14)/2);}
            marks.Children().Append(line);
        }
    }
    void show(){
        if(!enabled)return;
        if(stampTimer){paintPreview();return;}
        closePopup();
        auto dispatcher=Microsoft::UI::Dispatching::DispatcherQueue::GetForCurrentThread();
        if(!data->query||!dispatcher)return;
        stampTimer=dispatcher.CreateTimer();stampTimer.Interval(std::chrono::milliseconds(16));
        stampTimer.Tick([weak=weak_from_this()](auto&&,auto&&){if(auto self=weak.lock())self->refreshStamp();});
        stampTimer.Start();refreshStamp();
    }
    void refreshStamp(){
        if(!stampTimer||stampBusy)return;
        stampBusy=true;auto request=stampRequest;auto weak=weak_from_this();
        auto query=O({{L"type",S(L"toolbar_stamp")},{L"context",object(model,L"context")}});
        if(stamp.Size())query.SetNamedValue(L"known_request",N(num(stamp,L"request_id")));
        if(!RequestStamp(data->query,query,color(str(object(data->state,L"palette"),L"text")),
            [weak,request](J result,Imaging::WriteableBitmap bitmap){if(auto self=weak.lock();self&&request==self->stampRequest){
                self->stampBusy=false;if(bitmap)self->openPreview(result,bitmap);
                else if(auto scale=num(result,L"view_scale",num(self->stamp,L"view_scale"));self->stamp.Size()&&scale!=num(self->stamp,L"view_scale")){self->stamp.SetNamedValue(L"view_scale",N(scale));self->paintPreview();}
            }}))stampBusy=false;
    }
    void openPreview(J const& result,Imaging::WriteableBitmap const& bitmap){
        if(!bitmap||int(num(result,L"width"))!=bitmap.PixelWidth()||int(num(result,L"height"))!=bitmap.PixelHeight()||!root.XamlRoot())return;
        stamp=result;
        bitmap.Invalidate();
        if(preview&&preview.IsOpen()){stampImage.Source(bitmap);paintPreview();return;}
        auto weak=weak_from_this();
        previewFrame=Border();previewFrame.Background(data->brush(L"panel"));previewFrame.CornerRadius({8,8,8,8});
        previewFrame.BorderThickness({0,0,0,0});
        previewFrame.RequestedTheme(data->theme()==L"dark"?ElementTheme::Dark:ElementTheme::Light);
        previewFrame.Shadow(ThemeShadow());previewFrame.Translation({0,0,16});
        previewBody=Canvas();previewFrame.Child(previewBody);
        stampLayer=Canvas();stampImage=Image();stampImage.Source(bitmap);stampImage.Stretch(Stretch::Fill);
        stampLayer.Children().Append(stampImage);previewBody.Children().Append(stampLayer);
        fade=Shapes::Rectangle();fade.IsHitTestVisible(false);previewBody.Children().Append(fade);
        caption=label(data,L"");caption.VerticalAlignment(VerticalAlignment::Center);caption.TextWrapping(TextWrapping::NoWrap);
        captionSlot=Grid();captionSlot.Children().Append(caption);previewBody.Children().Append(captionSlot);
        bookmark=button(data,data->caption(L"tool_controls",L"bookmark_value"),[weak]{
            if(auto self=weak.lock())self->send(O({{L"type",S(L"toggle_slider_bookmark")},{L"control",self->control}}));
        });
        bookmarkIcon=0;
        AutomationProperties::SetAutomationId(bookmark,L"slider-bookmark-"+to_hstring(uint32_t(tileId)));
        previewBody.Children().Append(bookmark);bookmarkSelected.reset();
        preview=Primitives::Popup();preview.XamlRoot(root.XamlRoot());preview.Child(previewFrame);
        preview.ShouldConstrainToRootBounds(true);
        outsideHost=root.XamlRoot().Content();
        outside=box_value(PointerEventHandler([weak](auto&&,PointerRoutedEventArgs const& e){
            if(auto self=weak.lock();self&&!inside(e.OriginalSource(),self->sliderRow))self->closePopup();
        }));
        if(outsideHost)outsideHost.AddHandler(UIElement::PointerPressedEvent(),outside,true);
        preview.IsOpen(true);paintPreview();
    }
    void paintPreview(){
        if(!preview||!stamp.Size())return;
        AutomationProperties::SetName(previewFrame,tileLabel);
        auto geometry=toolbarUi(data->localization.get(),O({{L"type",S(L"slider_preview")},{L"control",control},{L"style",S(tileStyle)},{L"value",N(current)},
            {L"length",N(std::max(width,height))},{L"extent",N(num(stamp,L"extent"))},{L"view_scale",N(num(stamp,L"view_scale"))}})).GetObject();
        double side=num(geometry,L"side");
        previewFrame.Width(side);previewFrame.Height(side);
        auto box=object(geometry,L"stamp"),view=object(geometry,L"viewport");
        RectangleGeometry clip;clip.Rect(rectangle(view));stampLayer.Clip(clip);
        stampImage.Width(num(box,L"width"));stampImage.Height(num(box,L"height"));
        Canvas::SetLeft(stampImage,num(box,L"x"));Canvas::SetTop(stampImage,num(box,L"y"));
        stampImage.Opacity(num(geometry,L"opacity",1));
        double header=num(geometry,L"header_fade");
        fade.Visibility(header>0?Visibility::Visible:Visibility::Collapsed);
        if(header>0){
            auto panel=color(str(object(data->state,L"palette"),L"panel"));
            LinearGradientBrush gradient;gradient.StartPoint({0,0});gradient.EndPoint({0,1});
            GradientStop top;top.Color(alpha(panel,uint8_t(std::lround(255*num(geometry,L"header_fade_opacity",.4)))));top.Offset(0);GradientStop bottom;bottom.Color(alpha(panel,0));bottom.Offset(1);
            gradient.GradientStops().Append(top);gradient.GradientStops().Append(bottom);
            fade.Fill(gradient);fade.Width(side);fade.Height(header);
        }
        double radius=num(geometry,L"radius")*.54;previewFrame.CornerRadius({radius,radius,radius,radius});
        caption.Text(str(geometry,L"text"));place(captionSlot,object(geometry,L"caption"));
        place(bookmark,object(geometry,L"bookmark"));bookmark.CornerRadius({radius,radius,radius,radius});
        double glyph=num(geometry,L"icon",16);
        bool chosen=false;for(auto mark:array(model,L"bookmarks"))chosen=chosen||flag(mark.GetObject(),L"selected");
        if(chosen!=bookmarkSelected||glyph!=bookmarkIcon){
            bookmarkSelected=chosen;bookmarkIcon=glyph;bookmark.Content(icon(chosen?L"minus":L"plus",data->theme(),glyph));
        }
        auto tip=data->caption(L"tool_controls",chosen?L"remove_bookmark":L"bookmark_value");
        tooltip(bookmark,tip);AutomationProperties::SetName(bookmark,tip);
        auto anchor=root.TransformToVisual(nullptr).TransformBounds({0,0,float(root.ActualWidth()),float(root.ActualHeight())});
        auto window=root.XamlRoot().Size();
        double x=vertical?(anchor.X+anchor.Width+side+8<=window.Width?anchor.X+anchor.Width+8:anchor.X-side-8):anchor.X;
        double y=vertical?anchor.Y+(anchor.Height-side)/2:(anchor.Y+anchor.Height+side+8<=window.Height?anchor.Y+anchor.Height+8:anchor.Y-side-8);
        preview.HorizontalOffset(std::max(6.,std::min(x,window.Width-side-6)));
        preview.VerticalOffset(std::max(6.,std::min(y,window.Height-side-6)));
    }

    Field gradientField(J const& option){
        auto weak=weak_from_this();auto send=edit();
        auto shown=std::make_shared<J>(option);auto bindings=std::make_shared<Bindings>();auto popup=std::make_shared<std::shared_ptr<Bindings>>();
        auto face=button(data,str(option,L"label"),[]{});face.Padding({0});face.Background(clear());
        face.HorizontalContentAlignment(HorizontalAlignment::Stretch);face.VerticalContentAlignment(VerticalAlignment::Stretch);
        face.Content(CapyEffects::GradientRamp(data,[shown]{return object(object(*shown,L"value"),L"value");},data->panelMetric(L"control_height"),*bindings));
        AutomationProperties::SetAutomationId(face,L"toolbar-gradient");
        face.Click([weak,shown,popup,send](winrt::Windows::Foundation::IInspectable const& sender,auto&&){
            auto self=weak.lock();if(!self)return;
            self->closePopup();
            auto editorBindings=std::make_shared<Bindings>();
            auto body=CapyEffects::GradientEditor(self->data,{[shown]{return *shown;},
                [send](J action,hstring phase){send(O({{L"type",S(L"effect")},{L"action",CapyEffects::effectGesture(action,phase)}}));},
                []{return true;},L"toolbar-gradient-editor"},*editorBindings);
            body.Width(240);for(auto const& bind:*editorBindings)bind();*popup=editorBindings;
            self->editor=Flyout();self->editor.Content(body);TrackPopup(self->editor,self->data);
            self->editor.Closed([popup](auto&&,auto&&){popup->reset();});
            self->editor.ShowAt(sender.as<FrameworkElement>());
        });
        Field result;result.row=face;result.intrinsic=true;result.worded=true;
        result.update=[shown,bindings,popup,face](J const& entry){
            *shown=object(entry,L"Gradient");auto title=str(*shown,L"label");AutomationProperties::SetName(face,title);tooltip(face,title);
            for(auto const& bind:*bindings)bind();
            if(auto open=*popup)for(auto const& bind:*open)bind();
        };
        result.natural=[weak]{auto self=weak.lock();return winrt::Windows::Foundation::Size{float(self&&self->vertical?self->width:120),float(self?self->data->controlHeight():0)};};
        return result;
    }
    Field numericField(J const& option){
        auto weak=weak_from_this();
        auto id=str(option,L"id");auto settingSpec=object(option,L"numeric");
        auto info=toolbarUi(data->localization.get(),O({{L"type",S(L"numeric_info")},{L"id",S(id)},{L"control",settingSpec},{L"compact",B(true)},{L"units",B(true)}})).GetObject();
        struct State {double value=0;bool units=true;std::optional<Contact> contact;double startFill=0;};
        auto state=std::make_shared<State>();state->value=num(option,L"value");
        auto send=edit();
        auto set=[send,id,state](double value){state->value=value;send(O({{L"type",S(L"set_tool_setting")},{L"id",S(id)},{L"value",N(value)}}));};
        auto reset=[send,id]{send(O({{L"type",S(L"reset_tool_setting")},{L"id",S(id)}}));};
        NumberPresentation presentation;
        presentation.phase=[send,id](hstring const& phase,double value){send(O({{L"type",S(L"tool_setting_contact")},{L"id",S(id)},{L"phase",S(phase)},{L"value",N(value)}}));};
        presentation.title=[weak,id]{if(auto self=weak.lock())for(auto value:array(self->model,L"options")){
            auto entry=object(value.GetObject(),L"Numeric");if(str(entry,L"id")==id)return str(entry,L"label");
        }return hstring();};
        for(auto sample:array(info,L"samples"))presentation.widthSamples.push_back(sample.GetString());
        presentation.resolve=[state,data=data](J const& control,double value,J const& operation){
            return toolbarUi(data->localization.get(),O({{L"type",S(L"number")},{L"request",O({{L"control",control},{L"value",N(value)},{L"operation",operation}})},
                {L"compact",B(true)},{L"units",B(state->units)}})).GetObject();
        };
        auto title=str(option,L"label");
        auto bindings=std::make_shared<Bindings>();
        auto numberView=number(data,title,settingSpec,[state]{return state->value;},set,*bindings,nullptr,false,L"toolbar-setting-"+id,true,presentation);
        auto header=numberView.Children().GetAt(0).as<Grid>();auto inlineTrack=header.Children().GetAt(0).as<FrameworkElement>();
        Grid row;row.ColumnSpacing(4);
        ColumnDefinition lead;lead.Width({1,GridUnitType::Auto});row.ColumnDefinitions().Append(lead);
        ColumnDefinition rest;rest.Width({1,GridUnitType::Star});row.ColumnDefinitions().Append(rest);
        auto name=label(data,title);name.VerticalAlignment(VerticalAlignment::Center);
        Border glyph;glyph.Background(clear());glyph.Child(icon(str(info,L"icon"),data->theme()));glyph.VerticalAlignment(VerticalAlignment::Center);
        tooltip(glyph,title);
        for(FrameworkElement node:{FrameworkElement(name),FrameworkElement(glyph)})node.DoubleTapped([reset](auto&&,auto&&){reset();});
        row.Children().Append(name);row.Children().Append(glyph);Grid::SetColumn(numberView,1);row.Children().Append(numberView);
        numberView.VerticalAlignment(VerticalAlignment::Center);
        numberView.GotFocus([weak,view=make_weak(numberView)](auto&&,RoutedEventArgs const& e){
            if(auto self=weak.lock();self&&e.OriginalSource().try_as<TextBox>())if(auto owner=view.get())self->watchEdit(owner);
        });
        numberView.LostFocus([weak](auto&&,auto&&){if(auto self=weak.lock())self->unwatchEdit();});
        AutomationProperties::SetAutomationId(row,L"toolbar-field-"+id);
        Button face=button(data,title,[]{});edgeTag(face,L"edge_contact",S(L"input"));face.Background(clear());face.ManipulationMode(ManipulationModes::None);
        face.HorizontalContentAlignment(HorizontalAlignment::Stretch);face.VerticalContentAlignment(VerticalAlignment::Stretch);
        AutomationProperties::SetAutomationId(face,L"toolbar-face-"+id);
        auto faceValue=label(data,L"");faceValue.FontWeight(winrt::Windows::UI::Text::FontWeights::Normal());
        auto faceLabel=label(data,title);faceLabel.TextTrimming(TextTrimming::CharacterEllipsis);
        auto faceIcon=icon(str(info,L"icon"),data->theme());
        Grid faceContent;faceContent.RowSpacing(1);faceContent.ColumnSpacing(6);
        faceContent.Children().Append(faceIcon);faceContent.Children().Append(faceLabel);faceContent.Children().Append(faceValue);
        face.Content(faceContent);
        Grid cell;cell.Children().Append(row);cell.Children().Append(face);
        auto labeled=flag(style,L"labeled");
        auto updateFace=[weak,state,settingSpec,faceValue,labeled]{
            auto self=weak.lock();if(!self)return;
            auto format=[&](bool units){return str(toolbarUi(self->data->localization.get(),O({{L"type",S(L"number")},{L"request",O({{L"control",settingSpec},{L"value",N(state->value)},
                {L"operation",O({{L"type",S(L"format")}})}})},{L"compact",B(true)},{L"units",B(units)}})).GetObject(),L"text");};
            auto text=format(self->tileStyle!=L"small");
            double available=std::min(array(self->style,L"size").GetNumberAt(0),self->width>0?self->width:1e9)-(labeled?38:4);
            if(textWidth(self->data,eights(text))+2>available)text=format(false);
            faceValue.Text(text);
            faceValue.FontSize(self->data->textSize()*(self->tileStyle==L"small"&&text.size()>=4?.9:1.));
        };
        auto clicks=PointerGesture::Clicks(face,[](uint32_t,bool){});
        auto capture=captureControl(data,face,[state,clicks,phase=presentation.phase](uint32_t id,bool cancel,PointerRoutedEventArgs const*){
            if(!state->contact)return;auto finished=*state->contact;state->contact.reset();
            if(cancel||finished.moved)clicks->Suppress(id);
            if(finished.moved){state->value=cancel?finished.before:state->value;phase(cancel?L"cancel":L"up",state->value);}
        },PointerCaptureLoss::CompleteLift);
        face.Click([weak,state,clicks,settingSpec,currentTitle=presentation.title,phase=presentation.phase,set,reset](winrt::Windows::Foundation::IInspectable const& sender,auto&&){
            auto self=weak.lock();if(!self)return;
            if(clicks->SuppressClick())return;
            self->closePopup();
            Bindings bindings;StackPanel content;content.MinWidth(220);content.MaxWidth(320);
            NumberPresentation presentation;presentation.title=currentTitle;presentation.reset=reset;presentation.phase=phase;
            content.Children().Append(number(self->data,currentTitle(),settingSpec,[state]{return state->value;},set,bindings,nullptr,false,L"",false,presentation));
            for(auto const& bind:bindings)bind();
            self->editor=Flyout();self->editor.Content(content);TrackPopup(self->editor,self->data);
            self->editor.ShowAt(sender.as<FrameworkElement>());
        });
        face.AddHandler(UIElement::PointerPressedEvent(),box_value(PointerEventHandler([state,clicks,capture,settingSpec,data=data](winrt::Windows::Foundation::IInspectable const& sender,PointerRoutedEventArgs const& e){
            auto p=e.GetCurrentPoint(sender.as<UIElement>());
            if(state->contact||!clicks->Owns(p.PointerId())||p.PointerDeviceType()==NativeInput::PointerDeviceType::Mouse)return;
            if(!capture->Begin(e,false))return;
            state->contact=Contact{p.Position(),state->value};
            state->startFill=num(numeric(data->localization.get(),settingSpec,state->value,O({{L"type",S(L"format")}})),L"fill");
        })),true);
        face.AddHandler(UIElement::PointerMovedEvent(),box_value(PointerEventHandler([state,clicks,capture,settingSpec,set,phase=presentation.phase,data=data](winrt::Windows::Foundation::IInspectable const& sender,PointerRoutedEventArgs const& e){
            if(!state->contact||!capture->Owns(e.Pointer().PointerId()))return;
            auto p=e.GetCurrentPoint(sender.as<UIElement>()).Position();
            if(!state->contact->moved&&std::abs(p.Y-state->contact->start.Y)<8)return;
            if(!state->contact->moved&&phase)phase(L"down",state->value);
            state->contact->moved=true;clicks->Suppress(e.Pointer().PointerId());
            auto next=numeric(data->localization.get(),settingSpec,state->value,O({{L"type",S(L"position")},{L"position",N(state->startFill+(state->contact->start.Y-p.Y)/200)}}));
            if(num(next,L"value")!=state->value)set(num(next,L"value"));
        })),true);
        face.PointerWheelChanged([state,settingSpec,set,data=data](auto&&,PointerRoutedEventArgs const& e){
            auto delta=e.GetCurrentPoint(nullptr).Properties().MouseWheelDelta();if(!delta)return;
            e.Handled(true);
            auto next=numeric(data->localization.get(),settingSpec,state->value,O({{L"type",S(L"step")},{L"steps",N(delta>0?1:-1)}}));
            if(num(next,L"value")!=state->value)set(num(next,L"value"));
        });
        Field result;result.row=cell;result.worded=true;result.dispose=[capture]{capture->Cancel();};
        result.update=[state,updateFace,bindings,name,glyph,face,faceLabel,numberView,data=data](J const& option){
            auto title=str(object(option,L"Numeric"),L"label");name.Text(title);faceLabel.Text(title);tooltip(glyph,title);AutomationProperties::SetName(face,title);
            AutomationProperties::SetName(numberView,title);
            state->value=num(object(option,L"Numeric"),L"value");
            for(auto const& bind:*bindings)bind();
            updateFace();
        };
        result.orient=[weak,state,name,glyph,numberView,inlineTrack,face,faceLabel,faceIcon,faceValue,labeled,updateFace]{
            auto self=weak.lock();if(!self)return;
            state->units=!self->vertical||self->tileStyle!=L"small";
            name.Visibility(!self->vertical&&self->text?Visibility::Visible:Visibility::Collapsed);
            glyph.Visibility(!self->vertical&&!self->text?Visibility::Visible:Visibility::Collapsed);
            numberView.Visibility(self->vertical?Visibility::Collapsed:Visibility::Visible);
            face.Visibility(self->vertical?Visibility::Visible:Visibility::Collapsed);
            inlineTrack.Visibility(self->sliders?Visibility::Visible:Visibility::Collapsed);
            faceLabel.Visibility(labeled?Visibility::Visible:Visibility::Collapsed);
            auto content=face.Content().as<Grid>();content.RowDefinitions().Clear();content.ColumnDefinitions().Clear();
            if(labeled){
                ColumnDefinition iconColumn;iconColumn.Width({16,GridUnitType::Pixel});content.ColumnDefinitions().Append(iconColumn);
                ColumnDefinition textColumn;textColumn.Width({1,GridUnitType::Star});content.ColumnDefinitions().Append(textColumn);
                for(int i=0;i<2;++i){RowDefinition line;line.Height({1,GridUnitType::Star});content.RowDefinitions().Append(line);}
                content.Padding({8,4,8,4});Grid::SetRowSpan(faceIcon,2);Grid::SetColumn(faceLabel,1);Grid::SetColumn(faceValue,1);Grid::SetRow(faceValue,1);
                faceValue.HorizontalAlignment(HorizontalAlignment::Left);faceIcon.VerticalAlignment(VerticalAlignment::Center);
            }else{
                for(int i=0;i<2;++i){RowDefinition line;line.Height({1,GridUnitType::Auto});content.RowDefinitions().Append(line);}
                content.Padding({0,0,0,0});content.VerticalAlignment(VerticalAlignment::Center);
                Grid::SetRowSpan(faceIcon,1);Grid::SetRow(faceValue,1);Grid::SetColumn(faceValue,0);
                faceValue.HorizontalAlignment(HorizontalAlignment::Center);faceIcon.HorizontalAlignment(HorizontalAlignment::Center);
            }
            updateFace();
        };
        result.natural=[weak,currentTitle=presentation.title,info]{
            auto self=weak.lock();if(!self)return winrt::Windows::Foundation::Size{};
            double value=0;for(auto sample:array(info,L"samples"))value=std::max(value,textWidth(self->data,eights(sample.GetString())));
            double lead=self->text?textWidth(self->data,currentTitle()):16;
            return winrt::Windows::Foundation::Size{float(lead+4+value+14+(self->sliders?60:0)),float(self->data->controlHeight())};
        };
        return result;
    }
    Field rangeField(J const& interval){
        auto weak=weak_from_this();auto send=edit();auto bounds=array(interval,L"bounds");
        std::array<hstring,2> ids{str(objectAt(bounds,0),L"id"),str(objectAt(bounds,1),L"id")};
        auto range=RangeControl::Create(data,objectAt(bounds,0),objectAt(bounds,1),str(interval,L"label"),L"toolbar",sliders,
            [send,ids](int index,double value,hstring const& phase){
                send(O({{L"type",S(L"tool_setting_contact")},{L"id",S(ids[index])},{L"value",N(value)},{L"phase",S(phase)}}));});
        Field result;result.row=range->root;result.intrinsic=true;result.worded=true;result.across=range->root.Height();
        result.update=[range](J const& option){
            auto interval=object(option,L"Range");auto current=array(interval,L"bounds");
            range->Relabel(objectAt(current,0),objectAt(current,1),str(interval,L"label"));
            range->Update(num(objectAt(current,0),L"value"),num(objectAt(current,1),L"value"));
        };
        result.dispose=[range]{range->Dispose();};
        result.natural=[weak,range]{
            auto self=weak.lock();if(!self)return winrt::Windows::Foundation::Size{};
            range->root.Measure({std::numeric_limits<float>::infinity(),std::numeric_limits<float>::infinity()});
            auto desired=range->root.DesiredSize();
            return winrt::Windows::Foundation::Size{std::max(desired.Width,self->sliders?280.f:0.f),std::max(desired.Height,float(self->data->controlHeight()))};
        };
        return result;
    }
    Field checklistField(J const& checklist){
        auto weak=weak_from_this();auto list=checkList(data,checklist,L"toolbar-checklist-"+str(checklist,L"id"),[weak](J action){if(auto self=weak.lock())self->send(action);});
        Field result;result.row=list.root;result.intrinsic=true;
        result.update=[weak,list](J const& option){if(auto self=weak.lock();self&&list.update(object(option,L"Checklist")))self->measured=false;};
        result.natural=[list]{list.root.Measure({std::numeric_limits<float>::infinity(),std::numeric_limits<float>::infinity()});return list.root.DesiredSize();};
        return result;
    }
    Field choiceField(J const& choice){
        auto weak=weak_from_this();
        bool segmented=flag(choice,L"segmented");auto id=str(choice,L"id");auto items=array(choice,L"items");
        Field result;
        if(auto columns=uint32_t(num(choice,L"columns"));columns>0){
            auto grid=choiceGrid(data,choice,L"toolbar-segment-"+id,[weak](J action){if(auto self=weak.lock())self->send(action);});
            auto extent=winrt::Windows::Foundation::Size{float(18*columns),float(18*((items.Size()+columns-1)/columns))};
            result.row=grid.grid;result.intrinsic=true;result.natural=[extent]{return extent;};
            result.update=[grid,data=data](J const& option){grid.update(data,object(option,L"Choice"));};
            return result;
        }
        if(segmented){
            Grid row;
            AutomationProperties::SetName(row,str(choice,L"label"));AutomationProperties::SetAutomationId(row,L"toolbar-choice-"+id);
            std::vector<Button> buttons;std::vector<hstring> glyphs;
            for(uint32_t i=0;i<items.Size();++i){
                auto entry=items.GetObjectAt(i);auto action=object(entry,L"action");
                auto pick=button(data,str(entry,L"label"),[weak,action]{if(auto self=weak.lock())self->send(action);});
                pick.CornerRadius({0,0,0,0});pick.HorizontalAlignment(HorizontalAlignment::Stretch);pick.VerticalAlignment(VerticalAlignment::Stretch);
                glyphs.push_back(str(entry,L"icon"));tooltip(pick,str(entry,L"label"));
                AutomationProperties::SetAutomationId(pick,L"toolbar-segment-"+id+L"-"+to_hstring(i));
                row.Children().Append(pick);buttons.push_back(pick);
            }
            bool labeled=flag(choice,L"labeled");
            auto choiceStyle=toolbarUi(data->localization.get(),O({{L"type",S(L"choice_style")},{L"labeled",B(labeled)},{L"style",S(tileStyle)}})).GetObject();
            auto choiceSize=array(choiceStyle,L"size");
            auto choiceCaption=label(data,str(choice,L"label"));
            if(labeled){
                row.HorizontalAlignment(HorizontalAlignment::Right);row.Width(choiceSize.GetNumberAt(0)*items.Size());row.Height(choiceSize.GetNumberAt(1));
                Grid form;form.ColumnSpacing(8);
                ColumnDefinition title;title.Width({1,GridUnitType::Auto});form.ColumnDefinitions().Append(title);
                ColumnDefinition choiceColumn;choiceColumn.Width({1,GridUnitType::Star});form.ColumnDefinitions().Append(choiceColumn);
                choiceCaption.VerticalAlignment(VerticalAlignment::Center);form.Children().Append(choiceCaption);
                Grid::SetColumn(row,1);form.Children().Append(row);result.row=form;result.intrinsic=true;result.worded=true;
                result.natural=[data=data,choiceCaption,items,choiceSize]{return winrt::Windows::Foundation::Size{
                    float(textWidth(data,choiceCaption.Text())+8+items.Size()*choiceSize.GetNumberAt(0)),float(choiceSize.GetNumberAt(1))};};
            }else{result.row=row;result.segmented=int(items.Size());result.worded=true;}
            result.update=[weak,row,buttons,choiceCaption,labeled,data=data](J const& option){
                auto spec=object(option,L"Choice");AutomationProperties::SetName(row,str(spec,L"label"));
                if(choiceCaption.Text()!=str(spec,L"label")){choiceCaption.Text(str(spec,L"label"));if(auto self=weak.lock())self->measured=false;}
                auto current=array(spec,L"items");
                for(uint32_t i=0;i<std::min<uint32_t>(current.Size(),uint32_t(buttons.size()));++i){

                    auto item=current.GetObjectAt(i);bool chosen=flag(item,L"selected");auto title=str(item,L"label"),reason=str(item,L"disabled_reason");
                    buttons[i].Background(chosen?selected(data):data->brush(L"control_fill"));AutomationProperties::SetName(buttons[i],title);tooltip(buttons[i],reason.empty()?title:reason);AutomationProperties::SetHelpText(buttons[i],reason);AutomationProperties::SetItemStatus(buttons[i],chosen?data->caption(L"search",L"selected"):L"");
                }
            };
            result.orient=[weak,row,buttons,glyphs,labeled,choiceSize,choiceStyle]{
                auto self=weak.lock();if(!self)return;
                double tileW=array(self->style,L"size").GetNumberAt(0);
                bool stacked=!labeled&&self->vertical&&self->width<tileW*double(buttons.size());
                double radius=self->vertical?6:self->data->panelMetric(L"control_radius")*CornerFit,across=self->vertical?choiceSize.GetNumberAt(1):self->data->controlHeight();
                row.RowDefinitions().Clear();row.ColumnDefinitions().Clear();row.CornerRadius({radius,radius,radius,radius});
                if(labeled)row.Height(across);
                for(size_t i=0;i<buttons.size();++i){
                    if(stacked){RowDefinition line;line.Height({1,GridUnitType::Star});row.RowDefinitions().Append(line);Grid::SetRow(buttons[i],int(i));Grid::SetColumn(buttons[i],0);}
                    else{ColumnDefinition cell;cell.Width({1,GridUnitType::Star});row.ColumnDefinitions().Append(cell);Grid::SetColumn(buttons[i],int(i));Grid::SetRow(buttons[i],0);}
                    double first=i==0?radius:0,last=i+1==buttons.size()?radius:0;
                    buttons[i].CornerRadius(stacked?CornerRadius{first,first,last,last}:CornerRadius{first,last,last,first});
                    auto glyph=icon(glyphs[i],self->data->theme(),labeled?num(choiceStyle,L"icon"):self->vertical?self->iconSize:16);
                    if(labeled){AutomationProperties::SetAutomationId(glyph,L"icon-"+glyphs[i]);buttons[i].Width(choiceSize.GetNumberAt(0));buttons[i].Height(across);}
                    buttons[i].Content(glyph);
                }
            };
            return result;
        }
        auto pick=button(data,str(choice,L"label"),[]{});
        pick.Background(data->brush(L"control_fill"));pick.HorizontalContentAlignment(HorizontalAlignment::Stretch);
        pick.Padding({6,0,6,0});AutomationProperties::SetAutomationId(pick,L"toolbar-choice-"+id);
        auto labelText=std::make_shared<J>(choice);auto shown=std::make_shared<hstring>();auto widthKey=std::make_shared<hstring>();
        Grid content;content.ColumnSpacing(6);
        for(auto columnWidth:{GridLength{1,GridUnitType::Auto},GridLength{1,GridUnitType::Star},GridLength{1,GridUnitType::Auto}}){
            ColumnDefinition column;column.Width(columnWidth);content.ColumnDefinitions().Append(column);
        }
        auto glyph=icon(L"settings",data->theme());content.Children().Append(glyph);
        auto name=label(data,L"");name.TextTrimming(TextTrimming::CharacterEllipsis);
        name.VerticalAlignment(VerticalAlignment::Center);Grid::SetColumn(name,1);content.Children().Append(name);
        auto chevron=icon(L"chevron-down",data->theme(),16);Grid::SetColumn(chevron,2);content.Children().Append(chevron);
        pick.Content(content);
        pick.Click([weak,labelText](winrt::Windows::Foundation::IInspectable const& sender,auto&&){
            auto self=weak.lock();if(!self)return;
            MenuFlyout menu;TrackPopup(menu,self->data);
            for(auto value:array(*labelText,L"items")){
                auto entry=value.GetObject();auto action=object(entry,L"action");
                auto title=str(entry,L"label"),reason=str(entry,L"disabled_reason");
                RadioMenuFlyoutItem option;option.Text(title);option.IsChecked(flag(entry,L"selected"));option.GroupName(L"toolbar-choice");option.IsEnabled(flag(entry,L"enabled",true));option.FontSize(self->data->textSize());option.FontFamily(FontFamily(L"Segoe UI"));option.MinHeight(self->data->controlHeight()+self->data->panelMetric(L"control_spacing"));if(auto name=str(entry,L"icon");!name.empty()){ImageIcon glyph;glyph.Source(icon(name,self->data->theme()).Source());option.Icon(glyph);}AutomationProperties::SetItemStatus(option,flag(entry,L"selected")?self->data->caption(L"search",L"selected"):L"");tooltip(option,reason.empty()?title:reason);AutomationProperties::SetHelpText(option,reason);
                option.Click([weak,action](auto&&,auto&&){if(auto self=weak.lock())self->send(action);});
                menu.Items().Append(option);
            }
            menu.ShowAt(sender.as<FrameworkElement>());
        });
        result.row=pick;result.worded=true;
        result.update=[weak,pick,labelText,shown,glyph,name,widthKey](J const& option){
            auto self=weak.lock();if(!self)return;
            *labelText=object(option,L"Choice");auto current=array(*labelText,L"items");
            auto nextWidth=current.Stringify()+to_hstring(self->data->textSize())+self->data->language();
            if(nextWidth!=*widthKey){*widthKey=nextWidth;self->measured=false;}
            J chosen=current.Size()?objectAt(current,0):J{};
            for(auto value:current)if(flag(value.GetObject(),L"selected"))chosen=value.GetObject();
            auto title=str(*labelText,L"label"),reason=str(chosen,L"disabled_reason");AutomationProperties::SetName(pick,title);tooltip(pick,reason.empty()?title:reason);AutomationProperties::SetHelpText(pick,reason);
            name.Text(str(chosen,L"label"));AutomationProperties::SetItemStatus(pick,str(chosen,L"label"));
            auto key=str(chosen,L"icon")+L"|"+self->data->theme();
            if(key!=*shown){*shown=key;glyph.Source(icon(str(chosen,L"icon"),self->data->theme()).Source());}
        };
        result.orient=[weak,pick]{
            auto self=weak.lock();if(!self)return;
            auto content=pick.Content().try_as<Grid>();if(!content)return;
            bool compact=self->vertical&&!flag(self->style,L"labeled");
            content.Children().GetAt(1).as<FrameworkElement>().Visibility(compact?Visibility::Collapsed:Visibility::Visible);
            content.Children().GetAt(2).as<FrameworkElement>().Visibility(self->vertical?Visibility::Collapsed:Visibility::Visible);
            pick.Background(self->vertical?clear():self->data->brush(L"control_fill"));pick.Padding(self->vertical?(compact?Thickness{2,2,2,2}:Thickness{8,0,6,0}):Thickness{6,0,6,0});
            pick.HorizontalContentAlignment(compact?HorizontalAlignment::Center:HorizontalAlignment::Stretch);
        };
        result.natural=[pick,data=data]{
            pick.Visibility(Visibility::Visible);auto assigned=pick.Width();pick.Width(std::numeric_limits<double>::quiet_NaN());
            pick.Measure({std::numeric_limits<float>::infinity(),float(data->controlHeight())});auto desired=pick.DesiredSize();pick.Width(assigned);
            return desired;
        };
        return result;
    }
    Field actionField(J const& action){
        auto weak=weak_from_this();
        auto state=object(action,L"state");auto command=str(state,L"id");bool checkable=flag(action,L"checkable");
        if(checkable&&str(state,L"icon").empty()){
            auto check=compactCheck(data,label(data,str(state,L"label"),false));
            AutomationProperties::SetAutomationId(check,L"toolbar-action-"+command);
            check.Click([weak,command](auto&&,auto&&){if(auto self=weak.lock())self->send(O({{L"type",S(L"invoke")},{L"command",S(command)}}));});
            auto host=explainable(check);Field result;result.row=host;result.action=true;result.intrinsic=true;result.worded=true;
            auto choiceStyle=toolbarUi(data->localization.get(),O({{L"type",S(L"choice_style")},{L"labeled",B(true)},{L"style",S(tileStyle)}})).GetObject();
            result.natural=[data=data,check,choiceStyle]{return winrt::Windows::Foundation::Size{float(textWidth(data,check.Content().as<TextBlock>().Text())+32),float(array(choiceStyle,L"size").GetNumberAt(1))};};
            result.update=[weak,host,check,data=data](J const& option){
                auto current=object(object(option,L"Action"),L"state");bool enabled=flag(current,L"enabled");
                auto checkboxText=check.Content().as<TextBlock>();if(checkboxText.Text()!=str(current,L"label")){checkboxText.Text(str(current,L"label"));if(auto self=weak.lock())self->measured=false;}AutomationProperties::SetName(check,str(current,L"label"));
                check.IsChecked(flag(current,L"selected"));explain(host,check,enabled,str(current,L"tooltip"),str(current,L"disabled_reason"));
            };return result;
        }
        auto pick=button(data,str(state,L"label"),[weak,command]{
            if(auto self=weak.lock())self->send(O({{L"type",S(L"invoke")},{L"command",S(command)}}));
        });
        auto glyph=str(state,L"icon");
        if(glyph.empty())pick.Content(label(data,str(state,L"label")));
        else{pick.Content(icon(glyph,data->theme(),iconSize));double r=tileRadius*CornerFit;pick.CornerRadius({r,r,r,r});}
        AutomationProperties::SetAutomationId(pick,L"toolbar-action-"+command);
        auto host=explainable(pick);
        Field result;result.row=host;result.action=true;result.intrinsic=glyph.empty();result.worded=glyph.empty();
        if(result.intrinsic)result.natural=[data=data,pick,metrics=style]{return winrt::Windows::Foundation::Size{float(textWidth(data,pick.Content().as<TextBlock>().Text())+12),float(array(metrics,L"size").GetNumberAt(1))};};
        result.update=[weak,host,pick,checkable,data=data](J const& option){
            auto current=object(object(option,L"Action"),L"state");bool enabled=flag(current,L"enabled");
            if(auto title=pick.Content().try_as<TextBlock>();title&&title.Text()!=str(current,L"label")){title.Text(str(current,L"label"));if(auto self=weak.lock())self->measured=false;}
            AutomationProperties::SetName(pick,str(current,L"label"));explain(host,pick,enabled,str(current,L"tooltip"),str(current,L"disabled_reason"));pick.Opacity(enabled?1:.36);
            bool chosen=checkable&&flag(current,L"selected");
            pick.Background(chosen?selected(data):clear());AutomationProperties::SetItemStatus(pick,chosen?data->caption(L"search",L"selected"):L"");
        };
        return result;
    }
};

ToolbarComponent::ToolbarComponent(std::shared_ptr<WorkspaceData> data,J const& panel,J const& tile,
    J const& presentation,std::shared_ptr<WorkspaceGestures> const& gestures):impl(std::make_shared<Impl>()){
    impl->data=std::move(data);impl->gestures=gestures;impl->init(panel,tile,presentation);
}
ToolbarComponent::~ToolbarComponent()=default;
FrameworkElement ToolbarComponent::Root()const{return impl->root;}
void ToolbarComponent::Update(J const& tile){impl->Update(tile);}
void ToolbarComponent::Layout(J const& bounds,bool vertical){impl->Layout(bounds,vertical);}
