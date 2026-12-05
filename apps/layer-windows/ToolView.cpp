#include "pch.h"
#include "ToolView.h"
#include "RangeControl.h"
#include "NativeMenus.h"
#include "WorkspaceQuery.h"
#include "WorkspaceGeometry.h"
#include "EffectControls.h"

using namespace CapyUi;
namespace {
hstring settingsContext(J const& state){
    A selectedActions;
    auto tools=object(state,L"tool_set");
    for(auto key:{L"groups",L"subtools"})for(auto item:array(tools,key)){
        auto choice=item.GetObject();if(flag(choice,L"selected"))selectedActions.Append(object(choice,L"action"));
    }
    auto target=object(object(state,L"layer_tools"),L"editing_layer");
    return O({{L"tools",selectedActions},{L"preset",N(num(state,{L"brush",L"preset"}))},
        {L"target",N(num(target,L"id"))},{L"mask",B(flag(target,L"mask_selected"))}}).Stringify();
}
hstring itemSchema(A const& items){
    A keys;for(auto value:items){auto item=value.GetObject();
        keys.Append(O({{L"icon",S(str(item,L"icon"))},
            {L"action",object(item,L"action")},{L"preview",item.GetNamedValue(L"preview",JsonValue::CreateNullValue())}}));
    }return keys.Stringify();
}
Grid toolLabel(std::shared_ptr<WorkspaceData> const& data,J const& item,bool bold=true,bool trailingName=false,TextBlock* retainedTitle=nullptr){
    Grid row;row.ColumnSpacing(6);
    ColumnDefinition glyph;glyph.Width({16,GridUnitType::Pixel});row.ColumnDefinitions().Append(glyph);
    ColumnDefinition text;text.Width({1,GridUnitType::Star});row.ColumnDefinitions().Append(text);
    row.Children().Append(icon(str(item,L"icon"),data->theme()));
    auto title=label(data,str(item,L"label"),bold);title.TextTrimming(TextTrimming::CharacterEllipsis);
    title.VerticalAlignment(VerticalAlignment::Center);
    if(trailingName)title.TextAlignment(TextAlignment::Right);
    if(retainedTitle)*retainedTitle=title;Grid::SetColumn(title,1);row.Children().Append(title);return row;
}
struct ToolSetView : std::enable_shared_from_this<ToolSetView> {
    std::shared_ptr<WorkspaceData> data;
    StackPanel root,list;
    Panel groups{nullptr};
    Border divider;
    std::vector<Button> groupButtons,subtoolButtons;
    std::vector<TextBlock> groupTitles,subtoolTitles;
    std::vector<Image> previews;std::vector<std::array<Border,2>> captionSurfaces;hstring paintedTheme;
    hstring groupKey,subtoolKey;
    hstring panel;
    std::function<J()> projection;
    bool media()const{return panel==L"brush_sets"||panel==L"sculpt_sets";}
    ToolSetView(std::shared_ptr<WorkspaceData> data,hstring panel,std::function<J()> projection):data(std::move(data)),panel(std::move(panel)),projection(std::move(projection)){}
    void init(){
        groups=wrapPanel(media()?data->panelMetric(L"inset"):0,media()?44:data->controlHeight(),data->panelMetric(L"compound_spacing"),media(),media()?1:INT_MAX);
        root.UseLayoutRounding(false);root.Spacing(6);list.Spacing(2);
        auto weak=weak_from_this();
        divider=dividerLine(data,true);divider.Width(std::numeric_limits<double>::quiet_NaN());divider.HorizontalAlignment(HorizontalAlignment::Stretch);divider.Margin({4,0,4,0});
        AutomationProperties::SetAutomationId(divider,L"tool-set-divider");
        root.Children().Append(groups);root.Children().Append(divider);root.Children().Append(list);
        groups.Visibility(panel==L"tools"?Visibility::Collapsed:Visibility::Visible);
        list.Visibility(media()?Visibility::Collapsed:Visibility::Visible);
    }
    void rebuild(A const& items,bool group){
        auto& buttons=group?groupButtons:subtoolButtons;buttons.clear();
        auto& titles=group?groupTitles:subtoolTitles;titles.clear();
        if(group)groups.Children().Clear();else {list.Children().Clear();previews.clear();captionSurfaces.clear();}
        auto weak=weak_from_this();
        for(uint32_t i=0;i<items.Size();i++){
            auto item=items.GetObjectAt(i);auto action=object(item,L"action");TextBlock title;
            auto pick=button(data,str(item,L"label"),[weak,action]{if(auto self=weak.lock())self->data->dispatch(action);});
            edgeTag(pick,L"bubble_choice",action);
            auto request=to_string(O({{L"type",S(L"choice")},{L"action",action}}).Stringify());
            NativeString grab(capy_bubble_ui(data->localization.get(),request.c_str()),capy_string_free);
            if(grab){auto value=JsonValue::Parse(to_hstring(grab.get()));if(value.ValueType()==JsonValueType::Object&&str(value.GetObject(),L"kind")==L"variant")edgeTag(pick,L"edge_contact",S(L"pickup"));}
            auto shell=explainable(pick);pick.HorizontalContentAlignment(HorizontalAlignment::Stretch);
            pick.Padding({17,5,17,5});
            actionTooltip(data,shell,pick,[action,owner=make_weak(pick)]{auto pick=owner.get();return pick&&AutomationProperties::GetHelpText(pick).empty()?action:J{};});
            AutomationProperties::SetAutomationId(pick,(group?L"tool-group-":L"tool-subtool-")+to_hstring(i));
            if(group&&media())AutomationProperties::SetAutomationId(pick,(panel==L"sculpt_sets"?L"sculpt-set-":L"brush-set-")+str(item,L"icon"));
            if(group&&media()){
                pick.Padding({6,5,6,5});pick.Content(toolLabel(data,item,true,false,&title));twoLines(title);
            }else if(group){
                pick.Padding({6,0,6,0});pick.Content(toolLabel(data,item,true,true,&title));
            }else{
                Image previewImage{nullptr};std::array<Border,2> surfaces{nullptr,nullptr};
                pick.Padding({6,0,6,0});
                Grid content;
                RowDefinition stroke;stroke.Height({1,GridUnitType::Auto});content.RowDefinitions().Append(stroke);
                RowDefinition labelRow;labelRow.Height({1,GridUnitType::Auto});content.RowDefinitions().Append(labelRow);
                auto preview=item.GetNamedValue(L"preview",JsonValue::CreateNullValue());
                bool brush=preview.ValueType()==JsonValueType::Number;
                if(brush){
                    Image image;previewImage=image;image.Height(num(object(data->catalog,L"tool_preview_metrics"),L"preview_height"));image.Stretch(Stretch::Fill);
                    image.HorizontalAlignment(HorizontalAlignment::Stretch);
                    image.Source(BrushPreview(int(preview.GetNumber()),data->theme()));
                    content.Children().Append(image);
                }
                FrameworkElement caption{nullptr};
                if(brush){
                    Grid row;row.ColumnSpacing(data->panelMetric(L"group_spacing"));for(auto width:{GridUnitType::Auto,GridUnitType::Star,GridUnitType::Auto}){ColumnDefinition column;column.Width({1,width});row.ColumnDefinitions().Append(column);}
                    Border glyph;glyph.Width(data->controlHeight());glyph.Height(data->controlHeight());glyph.Child(icon(str(item,L"icon"),data->theme()));glyph.CornerRadius(data->controlCorner());row.Children().Append(glyph);
                    Border name;name.MinHeight(data->controlHeight());name.CornerRadius(data->controlCorner());name.Padding({data->panelMetric(L"field_padding"),0,data->panelMetric(L"field_padding"),0});
                    title=label(data,str(item,L"label"),true);title.TextTrimming(TextTrimming::CharacterEllipsis);title.VerticalAlignment(VerticalAlignment::Center);name.Child(title);Grid::SetColumn(name,2);row.Children().Append(name);surfaces={glyph,name};caption=row;
                }else {caption=toolLabel(data,item,true,false,&title);twoLines(title);}
                previews.push_back(previewImage);captionSurfaces.push_back(surfaces);
                Grid::SetRow(caption,1);content.Children().Append(caption);pick.Content(content);
            }
            buttons.push_back(pick);titles.push_back(title);if(group)groups.Children().Append(shell);else list.Children().Append(shell);
        }
        if(group){groups.InvalidateMeasure();}
    }
    void refresh(){
        auto view=projection?projection():J{};
        if(!view.Size())view=panel==L"brushes"?object(data->state,L"tool_set"):object(object(data->state,L"tool_panels"),panel.c_str());
        bool tonal=false;for(auto value:array(data->state,L"tool_extra"))tonal|=str(object(value.GetObject(),L"Choice"),L"id")==L"tonal-tones";
        bool themeChanged=paintedTheme!=data->theme();paintedTheme=data->theme();
        for(bool group:{true,false}){
            auto items=array(view,group?L"groups":L"subtools");auto key=itemSchema(items);
            auto& previous=group?groupKey:subtoolKey;
            if(previous!=key){previous=key;rebuild(items,group);}
            auto const& buttons=group?groupButtons:subtoolButtons;auto const& titles=group?groupTitles:subtoolTitles;auto shells=group?groups.Children():list.Children();
            for(uint32_t i=0;i<items.Size();i++){
                auto item=items.GetObjectAt(i);auto title=str(item,L"label");bool titleChanged=titles[i].Text()!=title;if(titleChanged)titles[i].Text(title);AutomationProperties::SetName(buttons[i],title);
                bool brush=!group&&previews[i];bool active=flag(item,L"selected");buttons[i].Background(active?(brush?data->brush(L"selection"):selected(data)):clear());
                if(brush){for(auto const& surface:captionSurfaces[i])surface.Background(data->tint(active?L"selection":L"panel",uint8_t(std::lround(num(object(data->catalog,L"tool_preview_metrics"),L"caption_opacity")*255))));if(themeChanged)previews[i].Source(BrushPreview(int(num(item,L"preview")),data->theme()));}
                bool enabled=flag(item,L"enabled",true);auto reason=str(item,L"disabled_reason");
                buttons[i].IsEnabled(enabled);buttons[i].IsHitTestVisible(enabled);buttons[i].Opacity(enabled?1:.36);buttons[i].Content().as<UIElement>().Opacity(enabled&&!reason.empty()?.36:1);
                if(titleChanged||AutomationProperties::GetHelpText(buttons[i])!=reason){AutomationProperties::SetHelpText(buttons[i],reason);tooltip(shells.GetAt(i),reason.empty()?title:reason);}
                if(!group)buttons[i].MinHeight(brush?num(object(data->catalog,L"tool_preview_metrics"),L"minimum_height"):tonal?36:44);
                AutomationProperties::SetItemStatus(buttons[i],active?data->caption(L"search",L"selected"):hstring());
            }
        }
        groups.Visibility(!groupButtons.empty()?Visibility::Visible:Visibility::Collapsed);
        bool both=groups.Visibility()==Visibility::Visible&&list.Visibility()==Visibility::Visible&&!groupButtons.empty()&&!subtoolButtons.empty();
        divider.Visibility(both?Visibility::Visible:Visibility::Collapsed);
    }
};
struct SettingsView : std::enable_shared_from_this<SettingsView> {
    std::shared_ptr<WorkspaceData> data;
    StackPanel root,body,modeSection;
    Bindings fields;
    hstring key;
    std::shared_ptr<hstring> fieldContext;
    std::shared_ptr<RangeControl> range;
    explicit SettingsView(std::shared_ptr<WorkspaceData> data):data(std::move(data)){root.Spacing(this->data->panelMetric(L"control_spacing"));}
    static bool picking(J const& state){
        auto tool=str(object(state,L"layer_tools"),L"tool");return tool==L"pick_visible"||tool==L"pick_layer";
    }
    void pickerChoice(std::function<hstring()> const& title,hstring const& id,std::function<std::vector<hstring>()> const& names,
        std::function<int(J const&)> current,std::function<void(int)> select){
        Grid row;row.ColumnSpacing(data->panelMetric(L"control_spacing"));row.MinHeight(data->controlHeight());
        ColumnDefinition caption;caption.Width({pickerLabelWidth(),GridUnitType::Pixel});row.ColumnDefinitions().Append(caption);
        ColumnDefinition value;value.Width({1,GridUnitType::Star});row.ColumnDefinitions().Append(value);
        auto text=label(data,title());text.FontSize(data->textSize());text.VerticalAlignment(VerticalAlignment::Center);
        text.TextWrapping(TextWrapping::NoWrap);row.Children().Append(text);
        ComboBox choices;choiceColors(data,choices);choices.MinWidth(0);choices.MinHeight(data->controlHeight());choices.Height(data->controlHeight());choices.FontSize(data->textSize());choices.FontWeight(Windows::UI::Text::FontWeights::Bold());choices.Padding({6,0,0,0});
        choices.HorizontalAlignment(HorizontalAlignment::Stretch);choices.VerticalAlignment(VerticalAlignment::Center);
        for(auto const& name:names())comboOption(choices,name);
        AutomationProperties::SetName(choices,title());AutomationProperties::SetAutomationId(choices,id);
        auto syncing=std::make_shared<bool>(false);
        choices.SelectionChanged([select,syncing,weak=make_weak(choices)](auto&&,auto&&){
            if(auto c=weak.get();c&&!*syncing&&c.SelectedIndex()>=0)select(c.SelectedIndex());
        });
        fields.emplace_back([weak=weak_from_this(),choices,syncing,current,title,names,text]{if(auto self=weak.lock()){
            auto caption=title();text.Text(caption);AutomationProperties::SetName(choices,caption);
            auto options=names();for(uint32_t i=0;i<options.size();++i)comboOptionText(choices,i,options[i]);
            auto index=current(object(self->data->state,L"color_picker"));
            if(choices.SelectedIndex()!=index){*syncing=true;selectIndex(choices,index);*syncing=false;}
        }});
        fields.emplace_back([weak=weak_from_this(),caption]{if(auto self=weak.lock())caption.Width({self->pickerLabelWidth(),GridUnitType::Pixel});});
        Grid::SetColumn(choices,1);row.Children().Append(choices);root.Children().Append(row);
    }
    void refreshPicker(){
        auto picker=object(data->state,L"color_picker");auto sizes=array(picker,L"sample_sizes");
        bool layers=flag(picker,L"can_sample_layer"),calibrating=flag(picker,L"calibrating");
        auto next=O({{L"picker",B(true)},{L"layers",B(layers)},{L"calibrating",B(calibrating)},{L"sizes",sizes}}).Stringify();
        if(next!=key){
            key=next;fields.clear();root.Children().Clear();root.Spacing(data->panelMetric(L"control_spacing"));
            auto weak=weak_from_this();
            auto sourceTitle=[weak]{if(auto self=weak.lock())return self->data->caption(L"sampler",L"source");return hstring();};
            auto sources=[weak,layers]{std::vector<hstring> names;if(auto self=weak.lock()){names.push_back(self->data->caption(L"sampler",L"visible_color"));if(layers)names.push_back(self->data->caption(L"sampler",L"selected_layer"));}return names;};
            if(!calibrating)pickerChoice(sourceTitle,L"picker-setting-source",sources,
                [](J const& value){return flag(value,L"layer")?1:0;},
                [weak](int index){if(auto self=weak.lock();self&&picking(self->data->state)&&flag(object(self->data->state,L"color_picker"),L"layer")!=(index==1))
                    self->data->dispatch(O({{L"type",S(L"color_picker")},{L"action",O({{L"kind",S(L"source")},{L"layer",B(index==1)}})}}));});
            std::vector<double> widths;for(auto value:sizes)widths.push_back(value.GetNumber());
            auto sizeTitle=[weak]{if(auto self=weak.lock())return self->data->caption(L"sampler",L"sample_size");return hstring();};
            auto names=[weak,widths]{std::vector<hstring> result;if(auto self=weak.lock())for(auto width:widths)
                for(auto value:array(object(object(self->data->catalog,L"native_copy"),L"sampler"),L"sizes")){
                    auto item=value.GetArray();if(item.GetNumberAt(0)==width){result.push_back(item.GetStringAt(1));break;}}
                return result;};
            pickerChoice(sizeTitle,L"picker-setting-size",names,
                [widths](J const& value){auto at=std::find(widths.begin(),widths.end(),num(value,L"sample_width"));return at==widths.end()?-1:int(at-widths.begin());},
                [weak,widths](int index){if(auto self=weak.lock();self&&picking(self->data->state)&&size_t(index)<widths.size()
                    &&num(object(self->data->state,L"color_picker"),L"sample_width")!=widths[index])
                    self->data->dispatch(O({{L"type",S(L"set_color_sample_size")},{L"width",N(widths[index])}}));});
        }
        for(auto const& bind:fields)bind.Apply();
    }
    mutable std::map<std::wstring,double> captionWidths;
    double captionWidth(std::vector<hstring> const& titles)const{
        std::wstring key=std::to_wstring(data->textSize())+data->language().c_str();for(auto const& title:titles){key+=L'\0';key+=title.c_str();}
        if(auto found=captionWidths.find(key);found!=captionWidths.end())return found->second;
        double width=0;for(auto const& title:titles){auto text=label(data,title,false,false);text.Measure({INFINITY,INFINITY});width=std::max(width,double(text.DesiredSize().Width));}width=std::min(120.,width);captionWidths.insert_or_assign(std::move(key),width);return width;
    }
    double pickerLabelWidth()const{return captionWidth({data->caption(L"sampler",L"source"),data->caption(L"sampler",L"sample_size")});}
    hstring actionGroupLabel(hstring const& id)const{return str(find(array(data->catalog,L"tool_action_groups"),L"id",id),L"label");}
    double actionLabelWidth()const{
        std::vector<hstring> titles;for(auto value:array(data->state,L"tool_actions")){auto item=value.GetObject();if(auto group=str(item,L"group");!group.empty()&&!flag(item,L"segmented"))titles.push_back(actionGroupLabel(group));}return captionWidth(titles);
    }
    void choiceRow(StackPanel const& parent,std::function<J()> const& read,hstring const& id,std::shared_ptr<hstring> const& context,std::function<double()> const& labelWidth){
        Grid row;row.ColumnSpacing(data->panelMetric(L"control_spacing"));
        ColumnDefinition caption;caption.Width({labelWidth(),GridUnitType::Pixel});row.ColumnDefinitions().Append(caption);
        ColumnDefinition field;field.Width({1,GridUnitType::Star});row.ColumnDefinitions().Append(field);
        auto title=label(data,str(read(),L"label"));title.VerticalAlignment(VerticalAlignment::Center);title.TextTrimming(TextTrimming::CharacterEllipsis);row.Children().Append(title);
        ComboBox choices;choiceColors(data,choices);choices.MinWidth(0);choices.MinHeight(data->controlHeight());choices.Height(data->controlHeight());choices.Padding({6,0,0,0});choices.FontSize(data->textSize());choices.FontWeight(Windows::UI::Text::FontWeights::Bold());
        choices.HorizontalAlignment(HorizontalAlignment::Stretch);
        AutomationProperties::SetAutomationId(choices,id);
        auto items=array(read(),L"items");for(uint32_t i=0;i<items.Size();++i){auto item=items.GetObjectAt(i);auto command=str(object(item,L"action"),L"command");comboOption(choices,str(item,L"label"),command.empty()?id+L"-"+to_hstring(i):L"tool-action-"+command);}
        auto weak=weak_from_this();auto syncing=std::make_shared<bool>(false);
        choices.SelectionChanged([weak,choices,read,syncing,context](auto&&,auto&&){if(auto self=weak.lock();self&&!*syncing&&!self->data->updating&&settingsContext(self->data->state)==*context&&choices.SelectedIndex()>=0){auto items=array(read(),L"items");if(uint32_t(choices.SelectedIndex())<items.Size())self->data->dispatch(object(items.GetObjectAt(choices.SelectedIndex()),L"action"));}});
        fields.emplace_back([choices,read,syncing,title,caption,labelWidth]{
            auto spec=read();auto name=str(spec,L"label");title.Text(name);AutomationProperties::SetName(choices,name);caption.Width({labelWidth(),GridUnitType::Pixel});
            bool enabled=false;*syncing=true;auto items=array(spec,L"items");for(uint32_t i=0;i<std::min<uint32_t>(items.Size(),choices.Items().Size());++i){auto item=items.GetObjectAt(i);comboOptionText(choices,i,str(item,L"label"));choices.Items().GetAt(i).as<ComboBoxItem>().IsEnabled(flag(item,L"enabled",true));enabled=enabled||flag(item,L"enabled",true);if(flag(item,L"selected"))selectIndex(choices,int(i));}*syncing=false;choices.IsEnabled(enabled);
        });
        Grid::SetColumn(choices,1);row.Children().Append(choices);parent.Children().Append(row);
    }
    void actionChoice(hstring const& group,std::shared_ptr<hstring> const& context){
        auto weak=weak_from_this();
        choiceRow(body,[weak,group]{if(auto self=weak.lock()){
            A items;for(auto value:array(self->data->state,L"tool_actions"))if(auto item=value.GetObject();str(item,L"group")==group){auto id=str(item,L"command");auto command=find(self->data->state,L"commands",L"id",id);items.Append(O({{L"label",S(str(command,L"label"))},{L"enabled",B(flag(command,L"enabled"))},{L"selected",B(flag(command,L"selected"))},{L"action",O({{L"type",S(L"invoke")},{L"command",S(id)}})}}));}
            return O({{L"label",S(self->actionGroupLabel(group))},{L"items",items}});
            }return J{};},L"tool-action-group-"+group,context,[weak]{if(auto self=weak.lock())return self->actionLabelWidth();return 0.;});
    }
    static A extraSchema(A const& extra){
        A result;for(auto value:extra){
            auto entry=value.GetObject();
            if(auto gradient=object(entry,L"Gradient");gradient.Size()){result.Append(object(object(gradient,L"gradient"),L"destination"));continue;}
            if(auto checklist=object(entry,L"Checklist");checklist.Size()){result.Append(O({{L"checklist",S(str(checklist,L"id"))},{L"items",S(itemSchema(array(checklist,L"items")))}}));continue;}
            auto choice=object(entry,L"Choice");
            result.Append(O({{L"id",S(str(choice,L"id"))},{L"segmented",B(flag(choice,L"segmented"))},{L"labeled",B(flag(choice,L"labeled"))},{L"columns",N(num(choice,L"columns"))},
                {L"beside",S(str(choice,L"beside"))},{L"before",S(str(choice,L"before"))},{L"heading",B(!str(choice,L"heading").empty())},{L"items",S(itemSchema(array(choice,L"items")))}}));
        }return result;
    }
    static J toolGradient(J const& state){
        for(auto value:array(state,L"tool_extra"))if(auto gradient=object(value.GetObject(),L"Gradient");gradient.Size())return gradient;
        return J{};
    }
    Grid segmented(size_t count){
        Grid row;row.ColumnSpacing(0);row.HorizontalAlignment(HorizontalAlignment::Stretch);
        for(size_t i=0;i<count;i++){ColumnDefinition column;column.Width({1,GridUnitType::Star});row.ColumnDefinitions().Append(column);}
        return row;
    }
    Button segment(hstring const& iconName,hstring const& name,hstring const& tooltip,hstring const& id,bool compact,size_t index,std::function<void()> action){
        auto pick=button(data,name,std::move(action));pick.Height(data->panelMetric(L"control_height"));pick.HorizontalAlignment(HorizontalAlignment::Stretch);
        pick.CornerRadius({0,0,0,0});pick.Content(icon(iconName,data->theme(),data->panelMetric(L"icon_size")));
        pick.Background(compact?data->brush(L"input"):clear());
        if(!compact&&index>0){pick.BorderThickness({1,0,0,0});pick.BorderBrush(data->tint(L"text",51));}
        CapyUi::tooltip(pick,tooltip);AutomationProperties::SetAutomationId(pick,id);
        return pick;
    }
    void selectionActions(){
        MenuFlyout menu;auto weak=weak_from_this();
        menu.Opening([weak](Windows::Foundation::IInspectable const& sender,auto&&){if(auto self=weak.lock()){
            auto menu=sender.as<MenuFlyout>();menu.Items().Clear();
            auto model=object(find(array(self->data->model,L"application_menus"),L"id",L"select"),L"model");
            NativeMenuItems(menu.Items(),array(model,L"sections"),self->data,[data=self->data](J action){data->dispatch(action);});
        }});
        TrackPopup(menu,data);
        Button open=button(data,data->caption(L"tool_controls",L"selection_menu"),[]{});open.MinHeight(data->controlHeight());open.HorizontalAlignment(HorizontalAlignment::Stretch);
        open.HorizontalContentAlignment(HorizontalAlignment::Stretch);open.Padding({6,0,6,0});open.Flyout(menu);
        Grid content;content.ColumnSpacing(data->panelMetric(L"control_spacing"));
        ColumnDefinition text;text.Width({1,GridUnitType::Star});content.ColumnDefinitions().Append(text);
        ColumnDefinition arrow;arrow.Width({1,GridUnitType::Auto});content.ColumnDefinitions().Append(arrow);
        auto title=label(data,data->caption(L"tool_controls",L"selection_menu"),true);title.VerticalAlignment(VerticalAlignment::Center);content.Children().Append(title);
        auto chevron=icon(L"chevron-down",data->theme(),12);chevron.VerticalAlignment(VerticalAlignment::Center);Grid::SetColumn(chevron,1);content.Children().Append(chevron);
        open.Content(content);AutomationProperties::SetAutomationId(open,L"selection-actions-menu");
        fields.emplace_back([weak,open,title]{if(auto self=weak.lock()){auto caption=self->data->caption(L"tool_controls",L"selection_menu");title.Text(caption);AutomationProperties::SetName(open,caption);}});
        modeSection.Children().Append(open);
    }
    void refresh(){
        if(picking(data->state))return refreshPicker();
        auto target=settingsContext(data->state);bool contextChanged=fieldContext&&*fieldContext!=target;A schema;hstring previousGroup;
        auto actions=array(data->state,L"tool_actions");auto extra=array(data->state,L"tool_extra");
        bool compact=false;for(auto value:extra)compact=compact||str(object(value.GetObject(),L"Choice"),L"id")==L"tonal-tones";
        for(auto value:array(data->state,L"tool_settings")){
            auto item=value.GetObject();auto group=str(item,L"group_id");auto numeric=object(item,L"numeric");
            schema.Append(O({{L"id",S(str(item,L"id"))},{L"group_boundary",B(previousGroup!=group)},{L"numeric",compact?numeric:O({{L"kind",S(str(numeric,L"kind"))}})},{L"preview",B(flag(item,L"preview"))}}));previousGroup=group;
        }
        bool gradient=false;for(auto value:extra)gradient=gradient||object(value.GetObject(),L"Gradient").Size()!=0;
        auto next=O({{L"context",S(gradient?target:hstring{})},{L"fields",schema},{L"actions",actions},{L"extra",extraSchema(extra)}}).Stringify();
        if(next!=key){
            auto context=fieldContext=std::make_shared<hstring>(target);
            key=next;fields.clear();if(range){range->Dispose();range=nullptr;}root.Children().Clear();hstring group;
            auto weak=weak_from_this();
            root.Spacing(data->panelMetric(L"group_spacing"));body=StackPanel();body.Spacing(data->panelMetric(L"control_spacing"));modeSection=StackPanel();modeSection.Spacing(data->panelMetric(L"control_spacing"));
            std::map<std::wstring,Grid> modeRows;std::map<std::wstring,size_t> modeIndices;bool selectionTool=false;
            for(auto value:actions){auto item=value.GetObject();auto id=str(item,L"group");selectionTool=selectionTool||id==L"selection-mode";
                if(flag(item,L"segmented")&&!modeRows.contains(id.c_str())){
                    size_t count=0;for(auto option:actions)if(str(option.GetObject(),L"group")==id)++count;
                    auto bar=segmented(count);AutomationProperties::SetAutomationId(bar,id==L"selection-mode"?L"selection-mode-row":L"tool-action-group-"+id);
                    AutomationProperties::SetName(bar,actionGroupLabel(id));modeRows.emplace(id.c_str(),bar);modeSection.Children().Append(bar);
                    fields.emplace_back([weak,bar,id]{if(auto self=weak.lock())AutomationProperties::SetName(bar,self->actionGroupLabel(id));});
                }
            }
            if(!modeRows.empty()){root.Children().Append(modeSection);if(selectionTool&&!compact)selectionActions();}
            root.Children().Append(body);
            std::map<std::wstring,J> beside;std::map<std::wstring,std::pair<J,StackPanel>> opening;
            for(auto value:extra){auto spec=object(value.GetObject(),L"Choice");if(auto target=str(spec,L"beside");!target.empty())beside.emplace(target.c_str(),spec);}
            for(auto value:extra){
                if(auto spec=object(value.GetObject(),L"Checklist");spec.Size()){
                    auto id=str(spec,L"id");auto list=checkList(data,spec,L"tool-checklist-"+id,[weak,context](J action){if(auto self=weak.lock();self&&settingsContext(self->data->state)==*context)self->data->dispatch(action);});
                    body.Children().Append(list.root);
                    fields.emplace_back([weak,list,id]{if(auto self=weak.lock())for(auto value:array(self->data->state,L"tool_extra"))if(auto current=object(value.GetObject(),L"Checklist");str(current,L"id")==id)list.update(current);});
                    continue;
                }
                if(object(value.GetObject(),L"Gradient").Size()){
                    body.Children().Append(CapyEffects::GradientEditor(data,{[weak]{if(auto self=weak.lock())return toolGradient(self->data->state);return J{};},
                        [weak,context](J action,hstring phase){
                            auto self=weak.lock();bool continuing=!phase.empty()&&phase!=L"down";
                            if(self&&(continuing||settingsContext(self->data->state)==*context))
                                self->data->dispatch(O({{L"type",S(L"effect")},{L"action",CapyEffects::effectGesture(action,phase)}}));
                        },[]{return true;},L"tool-gradient"},fields));
                    continue;
                }
                auto spec=object(value.GetObject(),L"Choice");auto items=array(spec,L"items");auto specId=str(spec,L"id");
                if(!str(spec,L"beside").empty())continue;
                StackPanel target=body;
                if(auto anchor=str(spec,L"before");!anchor.empty()){StackPanel holder;opening.emplace(anchor.c_str(),std::make_pair(spec,holder));target=holder;}
                if(!flag(spec,L"segmented")&&num(spec,L"columns")==0){
                    auto read=[weak,specId]{if(auto self=weak.lock())for(auto option:array(self->data->state,L"tool_extra"))if(auto current=object(option.GetObject(),L"Choice");str(current,L"id")==specId)return current;return J{};};
                    choiceRow(target,read,L"tool-choice-"+specId,context,[weak,read]{if(auto self=weak.lock())return self->captionWidth({str(read(),L"label")});return 0.;});continue;
                }
                auto bar=segmented(items.Size());AutomationProperties::SetName(bar,str(spec,L"label"));
                bool labeled=flag(spec,L"labeled");
                auto caption=label(data,str(spec,L"label"));
                if(labeled){
                    bar.HorizontalAlignment(HorizontalAlignment::Right);bar.Width(data->panelMetric(L"control_height")*items.Size());bar.Height(data->panelMetric(L"control_height"));bar.Margin({0,0,0,0});
                    Grid row;row.ColumnSpacing(data->panelMetric(L"control_spacing"));
                    ColumnDefinition title;title.Width({1,GridUnitType::Star});row.ColumnDefinitions().Append(title);
                    ColumnDefinition control;control.Width({1,GridUnitType::Auto});row.ColumnDefinitions().Append(control);
                    caption.TextWrapping(TextWrapping::Wrap);bar.VerticalAlignment(VerticalAlignment::Center);caption.VerticalAlignment(VerticalAlignment::Center);row.Children().Append(caption);
                    Grid::SetColumn(bar,1);row.Children().Append(bar);target.Children().Append(row);
                }
                AutomationProperties::SetAutomationId(bar,L"tool-choice-"+specId);
                fields.emplace_back([weak,bar,caption,specId]{if(auto self=weak.lock())for(auto option:array(self->data->state,L"tool_extra"))
                    if(auto current=object(option.GetObject(),L"Choice");str(current,L"id")==specId){AutomationProperties::SetName(bar,str(current,L"label"));caption.Text(str(current,L"label"));}});
                for(uint32_t i=0;i<items.Size();i++){
                    auto item=items.GetObjectAt(i);auto action=object(item,L"action");
                    auto pick=segment(str(item,L"icon"),str(item,L"label"),str(item,L"label"),L"tool-choice-"+specId+L"-"+to_hstring(i),true,i,
                        [weak,action,context]{if(auto self=weak.lock();self&&settingsContext(self->data->state)==*context)self->data->dispatch(action);});
                    if(labeled){
                        auto glyph=icon(str(item,L"icon"),data->theme(),data->panelMetric(L"icon_size"));AutomationProperties::SetAutomationId(glyph,L"icon-"+str(item,L"icon"));pick.Content(glyph);
                        pick.Width(data->panelMetric(L"control_height"));pick.Height(data->panelMetric(L"control_height"));
                    }
                    double first=i==0?data->panelMetric(L"control_radius")*CornerFit:0,last=i+1==items.Size()?data->panelMetric(L"control_radius")*CornerFit:0;pick.CornerRadius({first,last,last,first});
                    Grid::SetColumn(pick,int(i));bar.Children().Append(pick);
                    fields.emplace_back([weak,pick,specId,i,labeled,shownTheme=data->theme() ]() mutable{if(auto self=weak.lock()){
                        J current;for(auto option:array(self->data->state,L"tool_extra"))if(str(object(option.GetObject(),L"Choice"),L"id")==specId)current=object(option.GetObject(),L"Choice");
                        auto items=array(current,L"items");bool chosen=i<items.Size()&&flag(items.GetObjectAt(i),L"selected");
                        pick.Background(chosen?selected(self->data):self->data->brush(L"input"));
                        if(i<items.Size()){auto title=str(items.GetObjectAt(i),L"label");AutomationProperties::SetName(pick,title);tooltip(pick,str(items.GetObjectAt(i),L"disabled_reason",title));}
                        if(labeled&&shownTheme!=self->data->theme()){shownTheme=self->data->theme();auto glyph=icon(str(items.GetObjectAt(i),L"icon"),shownTheme,self->data->panelMetric(L"icon_size"));AutomationProperties::SetAutomationId(glyph,L"icon-"+str(items.GetObjectAt(i),L"icon"));pick.Content(glyph);}
                        AutomationProperties::SetItemStatus(pick,chosen?self->data->caption(L"search",L"selected"):hstring());
                    }});
                }
                if(!labeled)target.Children().Append(bar);
            }
            auto settings=array(data->state,L"tool_settings");StackPanel numbers{nullptr};bool numbersInline=false;
            for(auto value:settings){
                auto item=value.GetObject();auto id=str(item,L"id");
                if(compact&&id==L"tonal_upper")continue;
                if(compact&&id==L"tonal_lower"){
                    auto upper=find(settings,L"id",L"tonal_upper");
                    range=RangeControl::Create(data,item,upper,data->caption(L"tool_controls",L"range_hint"),L"tool-setting",true,
                        [weak,context](int index,double value,hstring const& phase){if(auto self=weak.lock();self&&settingsContext(self->data->state)==*context)
                            self->data->dispatch(O({{L"type",S(L"tool_setting_contact")},{L"id",S(index?L"tonal_upper":L"tonal_lower")},{L"value",N(value)},{L"phase",S(phase)}}));});
                    body.Children().Append(range->root);
                    fields.emplace_back([weak]{if(auto self=weak.lock();self&&self->range){
                        auto current=array(self->data->state,L"tool_settings");
                        auto lower=find(current,L"id",L"tonal_lower"),upper=find(current,L"id",L"tonal_upper");
                        self->range->Relabel(lower,upper,self->data->caption(L"tool_controls",L"range_hint"));
                        self->range->Update(num(lower,L"value"),num(upper,L"value"));
                    }});
                    continue;
                }
                if(group.empty()||group!=str(item,L"group_id")){
                    group=str(item,L"group_id");numbers=nullptr;numbersInline=false;auto anchor=beside.find(id.c_str());
                    auto open=opening.find(id.c_str());bool own=open!=opening.end()&&!str(open->second.first,L"heading").empty();
                    if(own){
                        auto title=label(data,str(open->second.first,L"heading"),true);title.Opacity(.55);title.Margin({0,body.Children().Size()?2.:0.,0,0});
                        body.Children().Append(title);body.Children().Append(open->second.second);auto specId=str(open->second.first,L"id");
                        fields.emplace_back([weak,title,specId]{if(auto self=weak.lock())for(auto option:array(self->data->state,L"tool_extra"))
                            if(auto spec=object(option.GetObject(),L"Choice");str(spec,L"id")==specId)title.Text(str(spec,L"heading"));});
                    }
                    if(!group.empty()||anchor!=beside.end()){
                        auto heading=label(data,anchor!=beside.end()?str(anchor->second,L"label"):str(item,L"group"),true);heading.Opacity(.55);heading.Margin({0,body.Children().Size()?2.:0.,0,0});body.Children().Append(heading);
                        auto specId=anchor!=beside.end()?str(anchor->second,L"id"):hstring();
                        fields.emplace_back([weak,heading,id,specId]{if(auto self=weak.lock()){
                            auto title=str(find(self->data->state,L"tool_settings",L"id",id),L"group");
                            if(!specId.empty())for(auto option:array(self->data->state,L"tool_extra"))if(auto spec=object(option.GetObject(),L"Choice");str(spec,L"id")==specId)title=str(spec,L"label");
                            heading.Text(title);}});
                    }
                    if(open!=opening.end()&&!own)body.Children().Append(open->second.second);
                    if(anchor!=beside.end()){
                        auto specId=str(anchor->second,L"id");
                        numbersInline=num(anchor->second,L"columns")>0;
                        auto grid=choiceGrid(data,anchor->second,L"tool-choice-"+specId,[weak,context](J action){
                            if(auto self=weak.lock();self&&settingsContext(self->data->state)==*context)self->data->dispatch(action);});
                        Grid row;row.ColumnSpacing(data->panelMetric(L"compound_spacing"));row.RowSpacing(data->panelMetric(L"control_spacing"));
                        for(auto width:{GridUnitType::Auto,GridUnitType::Star}){ColumnDefinition column;column.Width({1,width});row.ColumnDefinitions().Append(column);}
                        grid.grid.VerticalAlignment(VerticalAlignment::Center);row.Children().Append(grid.grid);
                        numbers=StackPanel();numbers.Spacing(data->panelMetric(L"compound_spacing"));Grid::SetColumn(numbers,1);row.Children().Append(numbers);body.Children().Append(row);
                        if(!numbersInline){for(int i=0;i<2;++i){RowDefinition part;part.Height({1,GridUnitType::Auto});row.RowDefinitions().Append(part);}Grid::SetColumnSpan(grid.grid,2);Grid::SetColumn(numbers,0);Grid::SetRow(numbers,1);Grid::SetColumnSpan(numbers,2);}
                        fields.emplace_back([weak,grid,specId]{if(auto self=weak.lock())for(auto option:array(self->data->state,L"tool_extra"))
                            if(auto spec=object(option.GetObject(),L"Choice");str(spec,L"id")==specId)grid.update(self->data,spec);});
                    }
                }
                NumberPresentation presentation;presentation.identity=[weak]{if(auto self=weak.lock())return settingsContext(self->data->state);return hstring{};};
                if(flag(item,L"preview"))presentation.phase=[weak,id,context](hstring const& phase,double value){if(auto self=weak.lock();self&&settingsContext(self->data->state)==*context)
                    self->data->dispatch(O({{L"type",S(L"tool_setting_contact")},{L"id",S(id)},{L"phase",S(phase)},{L"value",N(value)}}));};
                presentation.reset=[weak,id,context]{if(auto self=weak.lock();self&&settingsContext(self->data->state)==*context)
                    self->data->dispatch(O({{L"type",S(L"reset_tool_setting")},{L"id",S(id)}}));};
                presentation.title=[weak,id]{if(auto self=weak.lock())return str(find(self->data->state,L"tool_settings",L"id",id),L"label");return hstring();};
                presentation.spec=[weak,id]{if(auto self=weak.lock())return object(find(self->data->state,L"tool_settings",L"id",id),L"numeric");return J{};};
                auto control=number(data,str(item,L"label"),object(item,L"numeric"),
                    [weak,id]{if(auto self=weak.lock())return num(find(self->data->state,L"tool_settings",L"id",id),L"value");return 0.;},
                    [weak,id,context](double value){if(auto self=weak.lock();self&&settingsContext(self->data->state)==*context)
                        self->data->dispatch(O({{L"type",S(L"set_tool_setting")},{L"id",S(id)},{L"value",N(value)}}));},fields,nullptr,bool(numbers)&&numbersInline,L"tool-setting-"+id,compact,presentation);
                AutomationProperties::SetAutomationId(control,L"number-root-tool-setting-"+id);
                if(numbers&&numbersInline){
                    Grid line;line.ColumnSpacing(data->panelMetric(L"control_spacing"));
                    for(auto width:{GridUnitType::Auto,GridUnitType::Star}){ColumnDefinition column;column.Width({1,width});line.ColumnDefinitions().Append(column);}
                    auto text=label(data,str(item,L"label"));text.MinWidth(16);text.VerticalAlignment(VerticalAlignment::Center);line.Children().Append(text);
                    fields.emplace_back([text,title=presentation.title]{text.Text(title());});
                    Grid::SetColumn(control,1);line.Children().Append(control);numbers.Children().Append(line);
                }else if(numbers){numbers.Children().Append(control);
                }else if(compact){
                    Grid row;row.ColumnSpacing(data->panelMetric(L"control_spacing"));row.Height(data->controlHeight());
                    ColumnDefinition caption;caption.Width({1,GridUnitType::Auto});row.ColumnDefinitions().Append(caption);
                    ColumnDefinition fieldColumn;fieldColumn.Width({1,GridUnitType::Star});row.ColumnDefinitions().Append(fieldColumn);
                    auto text=label(data,str(item,L"label"));text.MinWidth(62);text.VerticalAlignment(VerticalAlignment::Center);row.Children().Append(text);
                    fields.emplace_back([text,title=presentation.title]{text.Text(title());});
                    control.VerticalAlignment(VerticalAlignment::Center);Grid::SetColumn(control,1);row.Children().Append(control);body.Children().Append(row);
                }else body.Children().Append(control);
            }
            std::map<std::wstring,Grid> actionRows;std::map<std::wstring,size_t> actionIndices;std::vector<hstring> groups;
            for(auto value:actions){
                auto item=value.GetObject();auto id=str(item,L"command"),group=str(item,L"group"),rowId=str(item,L"row");auto command=find(data->state,L"commands",L"id",id);
                auto invoke=[weak,id,context]{if(auto self=weak.lock();self&&settingsContext(self->data->state)==*context)self->data->dispatch(O({{L"type",S(L"invoke")},{L"command",S(id)}}));};
                if(flag(item,L"segmented")){
                    auto modes=modeRows.at(group.c_str());auto index=modeIndices[group.c_str()]++;
                    auto pick=segment(str(command,L"icon"),str(command,L"label"),str(command,L"tooltip"),L"tool-action-"+id,compact,index,invoke);
                    double r=data->panelMetric(L"control_radius")*CornerFit;pick.CornerRadius({index==0?r:0,index+1==modes.ColumnDefinitions().Size()?r:0,index+1==modes.ColumnDefinitions().Size()?r:0,index==0?r:0});Grid::SetColumn(pick,int(index));modes.Children().Append(pick);
                    fields.emplace_back([weak,id,pick,compact]{if(auto self=weak.lock()){auto command=find(self->data->state,L"commands",L"id",id);bool chosen=flag(command,L"selected");pick.IsEnabled(flag(command,L"enabled"));pick.Background(chosen?selected(self->data):compact?self->data->brush(L"input"):clear());AutomationProperties::SetItemStatus(pick,chosen?self->data->caption(L"search",L"selected"):hstring());AutomationProperties::SetName(pick,str(command,L"label"));tooltip(pick,str(command,L"tooltip"));}});
                }else if(!group.empty()){
                    if(std::find(groups.begin(),groups.end(),group)==groups.end()){groups.push_back(group);actionChoice(group,context);}
                }else if(flag(item,L"checkable")){
                    auto text=label(data,str(command,L"label"));auto check=compactCheck(data,text);check.HorizontalAlignment(HorizontalAlignment::Stretch);
                    AutomationProperties::SetName(check,str(command,L"label"));AutomationProperties::SetAutomationId(check,L"tool-action-"+id);check.Click([invoke](auto&&,auto&&){invoke();});
                    body.Children().Append(check);
                    fields.emplace_back([weak,id,check,text]{if(auto self=weak.lock()){auto command=find(self->data->state,L"commands",L"id",id);text.Text(str(command,L"label"));AutomationProperties::SetName(check,str(command,L"label"));check.IsEnabled(flag(command,L"enabled"));check.IsChecked(flag(command,L"selected"));tooltip(check,str(command,L"tooltip"));}});
                }else{
                    bool iconOnly=flag(item,L"icon_only");auto pick=button(data,str(command,L"label"),invoke);pick.MinHeight(iconOnly?data->panelMetric(L"control_height"):data->controlHeight());pick.Padding({iconOnly?0.:6.,0,iconOnly?0.:6.,0});pick.HorizontalAlignment(HorizontalAlignment::Stretch);
                    TextBlock caption{nullptr};if(iconOnly){pick.Width(data->panelMetric(L"control_height"));pick.Height(data->panelMetric(L"control_height"));pick.Content(icon(str(command,L"icon"),data->theme(),data->panelMetric(L"icon_size")));}
                    else{auto content=toolLabel(data,command,false,false,&caption);pick.HorizontalContentAlignment(HorizontalAlignment::Stretch);pick.Content(content);}
                    AutomationProperties::SetAutomationId(pick,L"tool-action-"+id);
                    if(rowId.empty())body.Children().Append(pick);else{
                        if(!actionRows.contains(rowId.c_str())){Grid row;row.ColumnSpacing(data->panelMetric(L"control_spacing"));for(auto other:actions)if(str(other.GetObject(),L"row")==rowId){ColumnDefinition column;column.Width({iconOnly?data->panelMetric(L"control_height"):1.,iconOnly?GridUnitType::Pixel:GridUnitType::Star});row.ColumnDefinitions().Append(column);}actionRows.emplace(rowId.c_str(),row);body.Children().Append(row);AutomationProperties::SetAutomationId(row,L"tool-action-row-"+rowId);}
                        auto row=actionRows.at(rowId.c_str());Grid::SetColumn(pick,int(actionIndices[rowId.c_str()]++));row.Children().Append(pick);
                    }
                    fields.emplace_back([weak,id,pick,caption]{if(auto self=weak.lock()){auto command=find(self->data->state,L"commands",L"id",id);auto title=str(command,L"label");for(auto value:array(object(self->data->state,L"canvas_bar"),L"completion")){auto item=value.GetObject();if(str(object(object(item,L"option"),L"Action"),L"id")==id||str(object(object(object(item,L"option"),L"Action"),L"state"),L"id")==id)title=str(item,L"label");}if(caption)caption.Text(title);AutomationProperties::SetName(pick,str(command,L"label"));pick.IsEnabled(flag(command,L"enabled"));tooltip(pick,str(command,L"tooltip"));}});
                }
            }

        }else if(contextChanged){
            if(range&&range->capture)range->capture->Cancel();
            for(auto const& bind:fields)bind.Apply(true);
            *fieldContext=target;
        }
        for(auto const& bind:fields)bind.Apply(contextChanged);
    }
};
}
FrameworkElement ToolSetPanel(std::shared_ptr<WorkspaceData> const& data,Bindings& bindings,hstring const& panel,std::function<J()> projection){
    auto view=std::make_shared<ToolSetView>(data,panel,std::move(projection));view->init();bindings.emplace_back([view]{view->refresh();});return view->root;
}
FrameworkElement ToolSettingsPanel(std::shared_ptr<WorkspaceData> const& data,Bindings& bindings){
    auto view=std::make_shared<SettingsView>(data);bindings.emplace_back([view]{view->refresh();});return view->root;
}
FrameworkElement BrushSizePanel(std::shared_ptr<WorkspaceData> const& data,Bindings& bindings){
    auto style=toolbarUi(data->localization.get(),O({{L"type",S(L"style")},{L"style",S(L"small")}})).GetObject();
    auto tile=array(data->catalog,L"brush_size_tile");
    float width=float(tile.GetNumberAt(0)),height=float(tile.GetNumberAt(1));double gap=num(style,L"gap");
    double radius=array(style,L"size").GetNumberAt(0)/2*CornerFit;
    auto ink=data->brush(L"text").Color();
    Media::LinearGradientBrush fade;fade.MappingMode(BrushMappingMode::Absolute);fade.StartPoint({0,0});fade.EndPoint({0,height});
    for(auto [offset,alpha]:{std::pair{.4,1.},std::pair{.65,.2},std::pair{1.,0.}}){
        Media::GradientStop stop;stop.Offset(offset);auto color=ink;color.A=uint8_t(std::lround(ink.A*alpha));stop.Color(color);fade.GradientStops().Append(stop);
    }
    auto grid=wrapPanel(width,height,gap);
    for(auto value:array(data->catalog,L"brush_sizes")){
        auto preset=value.GetObject();double size=num(preset,L"value");auto text=str(preset,L"label");
        auto action=O({{L"type",S(L"set_brush_size")},{L"value",N(size)}});
        auto pick=button(data,text+L" px",[data,action]{data->dispatch(action);});
        pick.Height(height);pick.CornerRadius({radius,radius,radius,radius});
        pick.HorizontalContentAlignment(HorizontalAlignment::Stretch);pick.VerticalContentAlignment(VerticalAlignment::Stretch);
        Grid content;double diameter=num(preset,L"preview_diameter");
        Microsoft::UI::Xaml::Shapes::Path dot;Media::EllipseGeometry circle;circle.Center({width/2,width/2});
        circle.RadiusX(diameter/2);circle.RadiusY(diameter/2);dot.Data(circle);dot.Fill(fade);
        dot.HorizontalAlignment(HorizontalAlignment::Left);dot.VerticalAlignment(VerticalAlignment::Top);content.Children().Append(dot);
        auto caption=label(data,text);caption.FontWeight(Windows::UI::Text::FontWeights::Normal());caption.LineHeight(data->textSize());
        caption.HorizontalAlignment(HorizontalAlignment::Center);caption.VerticalAlignment(VerticalAlignment::Bottom);caption.Margin({0,0,0,2});
        content.Children().Append(caption);pick.Content(content);
        AutomationProperties::SetAutomationId(pick,L"size-preset-"+text);actionTooltip(data,pick,[action]{return action;});
        grid.Children().Append(pick);
        bindings.emplace_back([data,pick,size]{
            bool chosen=num(data->state,{L"brush",L"diameter"})==size;pick.Background(chosen?selected(data):clear());
            AutomationProperties::SetItemStatus(pick,chosen?data->caption(L"search",L"selected"):hstring());
        });
    }
    return grid;
}
