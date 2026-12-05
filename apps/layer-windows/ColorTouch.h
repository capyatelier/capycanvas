#pragma once
#include "UiControls.h"
#include "NativeJson.h"
#include "PointerCompletion.h"
#include <winrt/Microsoft.UI.Input.h>

namespace CapyUi {
struct PanelTouchSample {
    Windows::Foundation::Point position;
    uint64_t time;
    void send(WorkspaceData& data,UIElement const& surface,uint32_t id,hstring const& phase,std::optional<uint64_t> row={})const{
        if(!data.input)return;
        double scale=surface.XamlRoot()?surface.XamlRoot().RasterizationScale():1.;
        A at;at.Append(N(position.X*scale));at.Append(N(position.Y*scale));
        auto packet=to_string(O({{L"type",S(row?L"layer_touch":L"color_touch")},{L"phase",S(phase)},{L"position",at}}).Stringify());
        if(row)packet=JsonUnsignedFields(std::move(packet),{{"row",*row}});
        data.input(JsonUnsignedFields(std::move(packet),{{"surface",reinterpret_cast<uintptr_t>(get_abi(surface))},{"id",id},{"time_ns",time}}));
    }
    static PanelTouchSample from(Microsoft::UI::Input::PointerPoint const& point){return {point.Position(),point.Timestamp()*1000};}
};
struct ColorTouches:PanelContacts<PanelTouchSample> {
    bool forward(WorkspaceData& data,UIElement const& surface,Microsoft::UI::Input::PointerPoint const& point,hstring phase,bool inside){
        if(point.PointerDeviceType()!=Microsoft::UI::Input::PointerDeviceType::Touch)return false;
        auto id=point.PointerId();
        if(point.Properties().IsCanceled())phase=L"cancel";
        auto sample=PanelTouchSample::from(point);
        if(phase==L"down"&&(!inside||!tracked.emplace(id,sample).second))return claimed;
        auto found=tracked.find(id);if(found==tracked.end())return false;
        found->second=sample;sample.send(data,surface,id,phase);
        if(pending())claimed=true;
        bool owned=claimed;
        if(phase==L"up"||phase==L"cancel")release(id);
        return owned;
    }
    void cancel(WorkspaceData& data,UIElement const& surface,uint32_t id){
        if(auto found=tracked.find(id);found!=tracked.end()){auto sample=found->second;release(id);sample.send(data,surface,id,L"cancel");}
    }
    void cancel(WorkspaceData& data,UIElement const& surface){
        for(auto const& [id,sample]:drain())sample.send(data,surface,id,L"cancel");
    }
};
}
